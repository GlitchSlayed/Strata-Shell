//! Render the compositor's weather shader in a GTK GLArea with its own context.
use adw::{gtk, prelude::*};
use smithay::backend::renderer::gles::ffi as gl;
use std::{cell::RefCell, ffi::CString, rc::Rc, time::Instant};

struct Scene {
    gl: gl::Gles2,
    _library: libloading::Library,
    program: u32,
    buffer: u32,
}
impl Scene {
    // GTK invokes this only with the area's GLES context current.
    unsafe fn new() -> Result<Self, String> {
        unsafe {
            let library = libloading::Library::new("libGLESv2.so.2").map_err(|e| e.to_string())?;
            let gl = gl::Gles2::load_with(|name| {
                let c = CString::new(name).unwrap();
                library
                    .get::<unsafe extern "C" fn()>(c.as_bytes_with_nul())
                    .map_or(std::ptr::null(), |f| *f as *const _)
            });
            let program = gl.CreateProgram();
            let mut shaders = Vec::new();
            for (kind, src) in [
                (
                    gl::VERTEX_SHADER,
                    "attribute vec2 pos;varying vec2 v_coords;void main(){v_coords=vec2(pos.x,-pos.y)*.5+.5;gl_Position=vec4(pos,0.,1.);}",
                ),
                (
                    gl::FRAGMENT_SHADER,
                    include_str!("../assets/shaders/weather.frag"),
                ),
            ] {
                let shader = gl.CreateShader(kind);
                shaders.push(shader);
                let source = CString::new(src).unwrap();
                gl.ShaderSource(shader, 1, &source.as_ptr(), std::ptr::null());
                gl.CompileShader(shader);
                gl.AttachShader(program, shader);
            }
            gl.BindAttribLocation(program, 0, c"pos".as_ptr());
            gl.LinkProgram(program);
            for shader in shaders {
                gl.DeleteShader(shader);
            }
            let mut ok = 0;
            gl.GetProgramiv(program, gl::LINK_STATUS, &mut ok);
            if ok == 0 {
                gl.DeleteProgram(program);
                return Err("Could not link the weather preview shader".into());
            }
            let mut buffer = 0;
            gl.GenBuffers(1, &mut buffer);
            gl.BindBuffer(gl::ARRAY_BUFFER, buffer);
            let vertices = [-1f32, -1., 3., -1., -1., 3.];
            gl.BufferData(
                gl::ARRAY_BUFFER,
                std::mem::size_of_val(&vertices) as isize,
                vertices.as_ptr().cast(),
                gl::STATIC_DRAW,
            );
            Ok(Self {
                gl,
                _library: library,
                program,
                buffer,
            })
        }
    }
    unsafe fn draw(&self, kind: i32, night: bool, phase: f32) {
        unsafe {
            let gl = &self.gl;
            gl.Disable(gl::DEPTH_TEST);
            gl.ClearColor(0., 0., 0., 0.);
            gl.Clear(gl::COLOR_BUFFER_BIT);
            gl.UseProgram(self.program);
            gl.Uniform1i(gl.GetUniformLocation(self.program, c"kind".as_ptr()), kind);
            gl.Uniform1i(
                gl.GetUniformLocation(self.program, c"night".as_ptr()),
                night as i32,
            );
            gl.Uniform1f(
                gl.GetUniformLocation(self.program, c"phase".as_ptr()),
                phase,
            );
            gl.Uniform1f(gl.GetUniformLocation(self.program, c"alpha".as_ptr()), 1.);
            gl.BindBuffer(gl::ARRAY_BUFFER, self.buffer);
            gl.EnableVertexAttribArray(0);
            gl.VertexAttribPointer(0, 2, gl::FLOAT, gl::FALSE, 0, std::ptr::null());
            gl.DrawArrays(gl::TRIANGLES, 0, 3);
            gl.DisableVertexAttribArray(0);
        }
    }
}
pub fn open(parent: &impl IsA<gtk::Window>, config: Rc<RefCell<crate::config::Config>>) {
    let dialog = adw::Window::builder()
        .transient_for(parent)
        .modal(true)
        .title("Weather Gallery")
        .default_width(360)
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
    content.append(&adw::HeaderBar::new());
    let area = gtk::GLArea::new();
    area.set_use_es(true);
    area.set_required_version(2, 0);
    area.set_size_request(160, 160);
    area.set_halign(gtk::Align::Center);
    content.append(&area);
    let controls = gtk::ListBox::new();
    controls.add_css_class("boxed-list");
    controls.set_margin_start(12);
    controls.set_margin_end(12);
    controls.set_margin_bottom(12);
    let kinds = gtk::StringList::new(&[
        "Clear",
        "Partly cloudy",
        "Overcast",
        "Fog",
        "Rain",
        "Snow",
        "Thunderstorm",
    ]);
    let kind = adw::ComboRow::builder()
        .title("Conditions")
        .model(&kinds)
        .build();
    let night = adw::SwitchRow::builder().title("Night").build();
    controls.append(&kind);
    controls.append(&night);
    content.append(&controls);
    let scene: Rc<RefCell<Option<Scene>>> = Default::default();
    let storage = scene.clone();
    let start = Instant::now();
    let animated = config.clone();
    for widget in [kind.clone().upcast::<gtk::Widget>(), night.clone().upcast()] {
        let target = area.downgrade();
        widget.connect_notify_local(
            Some(if widget.is::<adw::ComboRow>() {
                "selected"
            } else {
                "active"
            }),
            move |_, _| {
                if let Some(a) = target.upgrade() {
                    a.queue_render()
                }
            },
        );
    }
    area.connect_render(move |area, _| {
        let mut current = storage.borrow_mut();
        // The render signal makes this context and its framebuffer current.
        unsafe {
            if current.is_none() {
                match Scene::new() {
                    Ok(s) => *current = Some(s),
                    Err(e) => {
                        area.set_error(Some(&gtk::glib::Error::new(gio::IOErrorEnum::Failed, &e)));
                        return gtk::glib::Propagation::Stop;
                    }
                }
            }
            let settings = config.borrow();
            current.as_ref().unwrap().draw(
                kind.selected() as i32,
                night.is_active(),
                if settings.weather_animated && area.settings().is_gtk_enable_animations() {
                    start.elapsed().as_secs_f32() * settings.animation_speed
                } else {
                    0.1
                },
            );
        }
        gtk::glib::Propagation::Stop
    });
    area.connect_unrealize(move |area| {
        area.make_current();
        if let Some(s) = scene.borrow_mut().take()
            && area.error().is_none()
        {
            unsafe {
                s.gl.DeleteProgram(s.program);
                s.gl.DeleteBuffers(1, &s.buffer);
            }
        }
    });
    let last = std::cell::Cell::new(0);
    area.add_tick_callback(move |area, clock| {
        if animated.borrow().weather_animated
            && area.settings().is_gtk_enable_animations()
            && clock.frame_time() - last.get() >= 32_000
        {
            last.set(clock.frame_time());
            area.queue_render();
        }
        gtk::glib::ControlFlow::Continue
    });
    dialog.set_content(Some(&content));
    dialog.present();
}
