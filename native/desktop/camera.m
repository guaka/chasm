#import <AVFoundation/AVFoundation.h>
#import <CoreVideo/CoreVideo.h>
#import <Accelerate/Accelerate.h>

// Only enumerate devices here. Permission and capture are deferred until Start.
static NSArray<AVCaptureDevice *> *videoDevices(void) {
    NSArray *types;
    if (@available(macOS 14.0, *)) {
        types = @[AVCaptureDeviceTypeBuiltInWideAngleCamera, AVCaptureDeviceTypeExternal,
                  AVCaptureDeviceTypeContinuityCamera];
    } else {
        // The replacement symbol is only available from macOS 14.
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
        types = @[AVCaptureDeviceTypeBuiltInWideAngleCamera, AVCaptureDeviceTypeExternalUnknown];
#pragma clang diagnostic pop
    }
    return [AVCaptureDeviceDiscoverySession discoverySessionWithDeviceTypes:types
            mediaType:AVMediaTypeVideo position:AVCaptureDevicePositionUnspecified].devices;
}

void chasm_camera_list(void *context, void (*visit)(void *, const char *, const char *, bool)) {
    @autoreleasepool {
        for (AVCaptureDevice *device in videoDevices()) {
            if (!device.connected || !device.uniqueID.length) continue;
            bool continuity = false;
            if (@available(macOS 13.0, *)) continuity = device.isContinuityCamera;
            visit(context, device.uniqueID.UTF8String, device.localizedName.UTF8String, continuity);
        }
    }
}

static AVCaptureDevice *selectedCamera(NSString *identifier) {
    if (identifier.length) {
        for (AVCaptureDevice *device in videoDevices()) {
            if (device.connected && [device.uniqueID isEqualToString:identifier]) return device;
        }
        return nil;
    }
    if (@available(macOS 13.0, *)) {
        AVCaptureDevice *preferred = AVCaptureDevice.systemPreferredCamera;
        if (preferred.connected) return preferred;
    }
    return [AVCaptureDevice defaultDeviceWithMediaType:AVMediaTypeVideo];
}

// All session work and image conversion runs on one serial queue. Only the
// newest completed RGB frame crosses to the UI. No audio input is configured.
enum { Width = 960, Height = 540 };
@interface ChasmCamera : NSObject <AVCaptureVideoDataOutputSampleBufferDelegate>
@property(nonatomic, strong) dispatch_queue_t queue;
@property(nonatomic, strong) AVCaptureSession *session;
@property(nonatomic, strong) NSMutableData *bgra;
@property(nonatomic, strong) NSData *latest;
@property(nonatomic, copy) NSString *identifier;
@property(atomic) BOOL cancelled;
@property(atomic) int errorCode;
@end

@implementation ChasmCamera
- (void)start {
    dispatch_async(self.queue, ^{
        if (self.cancelled) return;
        AVCaptureDevice *device = selectedCamera(self.identifier);
        if (!device) { self.errorCode = -2; return; }
        AVCaptureDeviceInput *input = [AVCaptureDeviceInput deviceInputWithDevice:device error:NULL];
        AVCaptureSession *session = [AVCaptureSession new];
        AVCaptureVideoDataOutput *output = [AVCaptureVideoDataOutput new];
        output.alwaysDiscardsLateVideoFrames = YES;
        if (!input || ![session canAddInput:input]) { self.errorCode = -3; return; }
        [session addInput:input];
        if ([session canSetSessionPreset:AVCaptureSessionPreset1280x720])
            session.sessionPreset = AVCaptureSessionPreset1280x720;
        if (![session canAddOutput:output]) { self.errorCode = -3; return; }
        [session addOutput:output];
        output.videoSettings = @{(NSString *)kCVPixelBufferPixelFormatTypeKey: @(kCVPixelFormatType_32BGRA)};
        self.bgra = [NSMutableData dataWithLength:Width * Height * 4];
        if (self.cancelled) return;
        self.session = session;
        [output setSampleBufferDelegate:self queue:self.queue];
        [session startRunning];
        if (!session.running) self.errorCode = -3;
    });
}

- (void)captureOutput:(AVCaptureOutput *)output didOutputSampleBuffer:(CMSampleBufferRef)sample
       fromConnection:(AVCaptureConnection *)connection {
    @autoreleasepool {
        if (self.cancelled || !CMSampleBufferDataIsReady(sample)) return;
        CVPixelBufferRef buffer = CMSampleBufferGetImageBuffer(sample);
        if (!buffer) return;
        if (CVPixelBufferGetPixelFormatType(buffer) != kCVPixelFormatType_32BGRA ||
            CVPixelBufferLockBaseAddress(buffer, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) {
            self.errorCode = -3;
            return;
        }
        size_t w = CVPixelBufferGetWidth(buffer), h = CVPixelBufferGetHeight(buffer);
        size_t stride = CVPixelBufferGetBytesPerRow(buffer);
        size_t cropW = MIN(w, h * Width / Height), cropH = MIN(h, w * Height / Width);
        unsigned char *base = CVPixelBufferGetBaseAddress(buffer);
        vImage_Buffer crop = {base + ((h-cropH)/2)*stride + ((w-cropW)/2)*4, cropH, cropW, stride};
        vImage_Buffer src = {self.bgra.mutableBytes, Height, Width, Width * 4};
        vImage_Error result = vImageScale_ARGB8888(&crop, &src, NULL, kvImageNoFlags);
        CVPixelBufferUnlockBaseAddress(buffer, kCVPixelBufferLock_ReadOnly);
        if (result != kvImageNoError) { self.errorCode = -3; return; }
        NSMutableData *rgb = [NSMutableData dataWithLength:Width * Height * 3];
        vImage_Buffer dst = {rgb.mutableBytes, Height, Width, Width * 3};
        if (vImageConvert_BGRA8888toRGB888(&src, &dst, kvImageNoFlags) == kvImageNoError) {
            @synchronized(self) { self.latest = rgb; }
        }
    }
}
@end

void *chasm_camera_start(const char *identifier) {
    ChasmCamera *camera = [ChasmCamera new];
    if (identifier) camera.identifier = [NSString stringWithUTF8String:identifier];
    camera.queue = dispatch_queue_create("org.guaka.chasm.camera", DISPATCH_QUEUE_SERIAL);
    if (![NSBundle.mainBundle objectForInfoDictionaryKey:@"NSCameraUsageDescription"]) {
        camera.errorCode = -4;
    } else {
        [AVCaptureDevice requestAccessForMediaType:AVMediaTypeVideo completionHandler:^(BOOL granted) {
            if (granted) [camera start];
            else camera.errorCode = -1;
        }];
    }
    return (__bridge_retained void *)camera;
}

int chasm_camera_poll(void *handle, unsigned char *dst, size_t capacity) {
    ChasmCamera *camera = (__bridge ChasmCamera *)handle;
    if (camera.errorCode) return camera.errorCode;
    NSData *frame;
    @synchronized(camera) { frame = camera.latest; camera.latest = nil; }
    if (!frame) return 0;
    if (frame.length != capacity) return -3;
    [frame getBytes:dst length:capacity];
    return 1;
}

void chasm_camera_stop(void *handle) {
    ChasmCamera *camera = (__bridge_transfer ChasmCamera *)handle;
    camera.cancelled = YES;
    dispatch_async(camera.queue, ^{
        [camera.session stopRunning];
        camera.session = nil;
    });
}
