//! Fixed-resolution fullscreen output. The scene and final scale stay on the GPU.
use super::*;
use eframe::{
    egui_glow,
    glow::{self, HasContext},
};
use std::sync::Arc;

pub(super) struct Target {
    context: Context,
    painter: egui_glow::Painter,
    buffer: glow::Framebuffer,
    color: glow::Renderbuffer,
    size: [u32; 2],
}

fn fit(bounds: Rect, [width, height]: [u32; 2]) -> Rect {
    let size = vec2(width as f32, height as f32);
    Rect::from_center_size(bounds.center(), size * (bounds.size() / size).min_elem())
}

impl Target {
    fn new(gl: Arc<glow::Context>, size: [u32; 2]) -> Result<Self, String> {
        let [w, h] = size;
        // SAFETY: eframe owns the current GL context on the UI thread.
        let (buffer, color) = unsafe {
            let max = gl.get_parameter_i32(glow::MAX_RENDERBUFFER_SIZE) as u32;
            if w.max(h) > max {
                return Err("Resolution exceeds GPU limits".into());
            }
            let buffer = gl.create_framebuffer()?;
            let color = gl
                .create_renderbuffer()
                .inspect_err(|_| gl.delete_framebuffer(buffer))?;
            let previous = gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING);
            let render = gl.get_parameter_renderbuffer(glow::RENDERBUFFER_BINDING);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(buffer));
            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(color));
            gl.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, w as i32, h as i32);
            gl.framebuffer_renderbuffer(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::RENDERBUFFER,
                Some(color),
            );
            let complete =
                gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
            gl.bind_renderbuffer(glow::RENDERBUFFER, render);
            gl.bind_framebuffer(glow::FRAMEBUFFER, previous);
            if !complete {
                gl.delete_renderbuffer(color);
                gl.delete_framebuffer(buffer);
                return Err("Could not allocate fullscreen buffer".into());
            }
            (buffer, color)
        };
        let painter = egui_glow::Painter::new(gl.clone(), "", None, false).map_err(|e| {
            // SAFETY: only these two newly allocated objects need cleanup.
            unsafe {
                gl.delete_renderbuffer(color);
                gl.delete_framebuffer(buffer);
            }
            e.to_string()
        })?;
        Ok(Self {
            context: Context::default(),
            painter,
            buffer,
            color,
            size,
        })
    }

    pub fn paint(
        &mut self,
        ui: &Ui,
        stage: &mut visuals::Stage,
        player: &dyn audio::SceneSignal,
        song: &Song,
    ) {
        stage.fullscreen_pointer(ui, fit(ui.max_rect(), self.size));
        let [w, h] = self.size;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w as f32, h as f32))),
            max_texture_side: Some(4096),
            time: Some(ui.input(|i| i.time)),
            ..Default::default()
        };
        let output = self.context.run(input, |ctx| {
            CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                stage.paint(ui, player, song, ui.max_rect());
            });
        });
        let jobs = self
            .context
            .tessellate(output.shapes, output.pixels_per_point);
        let gl = self.painter.gl().clone();
        let buffer = self.buffer;
        // SAFETY: render into this target's own attachment and restore the
        // window framebuffer before eframe draws the parent pass.
        unsafe {
            let previous = gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(buffer));
            self.painter.clear(self.size, [0., 0., 0., 1.]);
            self.painter.paint_and_update_textures(
                self.size,
                output.pixels_per_point,
                &jobs,
                &output.textures_delta,
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, previous);
        }
        let bounds = ui.max_rect();
        ui.painter().rect_filled(bounds, 0., Color32::BLACK);
        ui.painter().add(PaintCallback {
            rect: fit(bounds, self.size),
            callback: Arc::new(egui_glow::CallbackFn::new(move |info, painter| {
                let gl = painter.gl();
                let area = info.viewport_in_pixels();
                let (x, y) = (area.left_px, area.from_bottom_px);
                // SAFETY: the target lives through this frame's paint callback.
                unsafe {
                    gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(buffer));
                    gl.blit_framebuffer(
                        0,
                        0,
                        w as i32,
                        h as i32,
                        x,
                        y,
                        x + area.width_px,
                        y + area.height_px,
                        glow::COLOR_BUFFER_BIT,
                        glow::LINEAR,
                    );
                    gl.bind_framebuffer(glow::READ_FRAMEBUFFER, painter.intermediate_fbo());
                }
            })),
        });
    }

    fn destroy(mut self) {
        let gl = self.painter.gl();
        // SAFETY: called once on the render thread before context destruction.
        unsafe {
            gl.delete_renderbuffer(self.color);
            gl.delete_framebuffer(self.buffer);
        }
        self.painter.destroy();
    }
}

impl App {
    pub(super) fn release_target(&mut self) {
        if let Some(target) = self.target.take() {
            self.visuals.clear_textures();
            target.destroy();
        }
    }

    pub(super) fn prepare_target(&mut self, frame: &eframe::Frame) {
        let size = self
            .presentation
            .as_ref()
            .and(self.settings.fullscreen)
            .map(|s| s.dimensions());
        if self.target.as_ref().map(|t| t.size) == size {
            return;
        }
        self.release_target();
        if let Some(size) = size
            && let Some(gl) = frame.gl()
        {
            match Target::new(gl.clone(), size) {
                Ok(target) => {
                    self.visuals.clear_textures();
                    self.target = Some(target);
                }
                Err(e) => {
                    self.status = format!("Using native resolution · {e}");
                    self.settings.fullscreen = None;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fits_without_stretching_or_cropping() {
        for size in [vec2(1512., 982.), vec2(3440., 1440.), vec2(1080., 1920.)] {
            let bounds = Rect::from_min_size(Pos2::ZERO, size);
            let r = fit(bounds, [3840, 2160]);
            assert_eq!(r.center(), bounds.center());
            assert!(bounds.expand(0.01).contains_rect(r));
            assert!((r.aspect_ratio() - 16. / 9.).abs() < 1e-5);
        }
    }
}
