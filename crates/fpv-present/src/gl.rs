//! The GPU side: three textures (Y, U, V), one shader, one triangle.
#![allow(unsafe_code)] // OpenGL is a C API; every call into it is `unsafe`.

use crate::color::{letterbox, yuv_to_rgb};
use crate::{Error, Picture};
use glow::HasContext;

// A single triangle big enough to cover the screen, built from the vertex
// number alone, so no vertex data has to be uploaded.
const VERTEX: &str = "#version 300 es
out vec2 uv;
void main() {
    vec2 p = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2);
    uv = vec2(p.x, 1.0 - p.y); // picture row 0 is the top
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}";

// Read brightness and colour from the three planes, convert to RGB.
// Scaling to window size is done by the GPU's built-in bilinear filter:
// the cheapest option, and the reason this path is light on weak GPUs.
const FRAGMENT: &str = "#version 300 es
precision mediump float;
in vec2 uv;
out vec4 color;
uniform sampler2D tex_y, tex_u, tex_v;
uniform mat3 to_rgb;
uniform vec3 offset;
void main() {
    vec3 yuv = vec3(texture(tex_y, uv).r, texture(tex_u, uv).r, texture(tex_v, uv).r);
    color = vec4(to_rgb * (yuv - offset), 1.0);
}";

pub struct Renderer {
    gl: glow::Context,
    program: glow::Program,
    /// Each stays bound to its own texture unit (0, 1, 2) for good.
    _textures: [glow::Texture; 3],
    /// Size each texture was last allocated with; reallocate only on change.
    sizes: [(u32, u32); 3],
    video: (u32, u32),
    has_picture: bool,
}

impl Renderer {
    /// # Safety
    /// A GL ES 3 context must be current on this thread, and stay current
    /// whenever any method of the returned value is called.
    pub unsafe fn new(gl: glow::Context) -> Result<Self, Error> {
        let program = gl.create_program().map_err(Error)?;
        for (kind, source) in [
            (glow::VERTEX_SHADER, VERTEX),
            (glow::FRAGMENT_SHADER, FRAGMENT),
        ] {
            let shader = gl.create_shader(kind).map_err(Error)?;
            gl.shader_source(shader, source);
            gl.compile_shader(shader);
            if !gl.get_shader_compile_status(shader) {
                return Err(Error(format!("shader: {}", gl.get_shader_info_log(shader))));
            }
            gl.attach_shader(program, shader);
        }
        gl.link_program(program);
        if !gl.get_program_link_status(program) {
            return Err(Error(format!(
                "shader link: {}",
                gl.get_program_info_log(program)
            )));
        }
        gl.use_program(Some(program));

        let vao = gl.create_vertex_array().map_err(Error)?;
        gl.bind_vertex_array(Some(vao));

        let mut textures = Vec::new();
        for (unit, name) in ["tex_y", "tex_u", "tex_v"].into_iter().enumerate() {
            let tex = gl.create_texture().map_err(Error)?;
            gl.active_texture(glow::TEXTURE0 + unit as u32);
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            for (param, value) in [
                (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
                (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
                (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
            ] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, param, value as i32);
            }
            let location = gl.get_uniform_location(program, name);
            gl.uniform_1_i32(location.as_ref(), unit as i32);
            textures.push(tex);
        }
        // Rows of our planes are not padded to 4 bytes.
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
        Ok(Self {
            gl,
            program,
            _textures: [textures[0], textures[1], textures[2]],
            sizes: [(0, 0); 3],
            video: (1, 1),
            has_picture: false,
        })
    }

    /// Copy a picture's three planes into GPU textures.
    pub fn upload(&mut self, picture: &Picture) {
        let gl = &self.gl;
        for (i, plane) in picture.planes.iter().enumerate() {
            // SAFETY: context is current (see `new`). The slice outlives the
            // call and holds at least stride * height bytes (checked by the caller).
            unsafe {
                gl.active_texture(glow::TEXTURE0 + i as u32);
                // Tell GL how long a row really is in memory, so padded rows
                // need no repacking on our side.
                gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, plane.stride as i32);
                if self.sizes[i] != (plane.width, plane.height) {
                    gl.tex_image_2d(
                        glow::TEXTURE_2D,
                        0,
                        glow::R8 as i32,
                        plane.width as i32,
                        plane.height as i32,
                        0,
                        glow::RED,
                        glow::UNSIGNED_BYTE,
                        glow::PixelUnpackData::Slice(Some(plane.data)),
                    );
                    self.sizes[i] = (plane.width, plane.height);
                } else {
                    gl.tex_sub_image_2d(
                        glow::TEXTURE_2D,
                        0,
                        0,
                        0,
                        plane.width as i32,
                        plane.height as i32,
                        glow::RED,
                        glow::UNSIGNED_BYTE,
                        glow::PixelUnpackData::Slice(Some(plane.data)),
                    );
                }
            }
        }
        let (matrix, offset) = yuv_to_rgb(picture.matrix, picture.full_range);
        // SAFETY: context is current; uniforms belong to the bound program.
        unsafe {
            let loc = gl.get_uniform_location(self.program, "to_rgb");
            gl.uniform_matrix_3_f32_slice(loc.as_ref(), false, &matrix);
            let loc = gl.get_uniform_location(self.program, "offset");
            gl.uniform_3_f32(loc.as_ref(), offset[0], offset[1], offset[2]);
        }
        self.video = (picture.planes[0].width, picture.planes[0].height);
        self.has_picture = true;
    }

    /// Read back what was just drawn, as RGBA rows from the BOTTOM up
    /// (OpenGL's order). For debugging and tests, not for playback.
    pub fn read_pixels(&self, window: (i32, i32)) -> Vec<u8> {
        let mut pixels = vec![0u8; (window.0 * window.1 * 4) as usize];
        // SAFETY: context is current; the buffer holds width*height*4 bytes,
        // exactly what an RGBA/UNSIGNED_BYTE read of this size writes.
        unsafe {
            self.gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
            self.gl.read_pixels(
                0,
                0,
                window.0,
                window.1,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut pixels)),
            );
        }
        pixels
    }

    /// Draw the last uploaded picture, letterboxed into a window of this size.
    pub fn draw(&self, window: (i32, i32)) {
        let gl = &self.gl;
        // SAFETY: context is current.
        unsafe {
            gl.viewport(0, 0, window.0, window.1);
            gl.clear_color(0.0, 0.0, 0.0, 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
            if self.has_picture {
                let (x, y, w, h) = letterbox(window, self.video);
                gl.viewport(x, y, w, h);
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
            }
        }
    }
}
