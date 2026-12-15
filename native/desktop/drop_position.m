#import <AppKit/AppKit.h>

// Finder drags don't reliably send mouse-moved events to the destination.
// Read the pointer in the actual winit view, in top-left logical points.
bool chasm_drop_position(void *handle, float *x, float *y) {
    NSView *view = (__bridge NSView *)handle;
    NSWindow *window = view.window;
    if (!window) return false;
    NSPoint p = [view convertPoint:window.mouseLocationOutsideOfEventStream fromView:nil];
    NSRect bounds = view.bounds;
    *x = p.x - NSMinX(bounds);
    *y = view.isFlipped ? p.y - NSMinY(bounds) : NSMaxY(bounds) - p.y;
    return NSPointInRect(p, bounds);
}
