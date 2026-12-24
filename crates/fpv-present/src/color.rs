//! Colour maths, kept free of any GPU code so it can be unit-tested.
//!
//! Video is stored as YUV: one brightness value (Y) and two colour-difference
//! values (U, V) per pixel. Screens want RGB. Converting is one matrix
//! multiply per pixel, done by the GPU; this module computes the matrix.

/// Which standard defines the YUV ↔ RGB relationship.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Matrix {
    /// Standard-definition video.
    Bt601,
    /// HD video; also our guess when a file does not say.
    Bt709,
}

/// Returns `(matrix, offset)` such that `rgb = matrix * (yuv - offset)`,
/// with all values in 0..1 as a GPU texture delivers them. The matrix is in
/// column-major order, as OpenGL expects.
///
/// `full_range` false ("limited", the norm for video): Y uses 16..235 and
/// U/V use 16..240 out of 0..255. True: all use 0..255.
pub fn yuv_to_rgb(matrix: Matrix, full_range: bool) -> ([f32; 9], [f32; 3]) {
    // Kr and Kb say how much red and blue contribute to brightness.
    let (kr, kb) = match matrix {
        Matrix::Bt601 => (0.299, 0.114),
        Matrix::Bt709 => (0.2126, 0.0722),
    };
    let kg = 1.0 - kr - kb;
    // Stretch limited-range values back out to 0..1.
    let (y_scale, c_scale, y_off) = if full_range {
        (1.0, 1.0, 0.0)
    } else {
        (255.0 / 219.0, 255.0 / 224.0, 16.0 / 255.0)
    };
    let r_v = 2.0 * (1.0 - kr) * c_scale;
    let b_u = 2.0 * (1.0 - kb) * c_scale;
    let g_u = -2.0 * (1.0 - kb) * kb / kg * c_scale;
    let g_v = -2.0 * (1.0 - kr) * kr / kg * c_scale;
    #[rustfmt::skip]
    let m = [
        // column for Y        column for U   column for V
        y_scale, y_scale, y_scale,
        0.0,     g_u,     b_u,
        r_v,     g_v,     0.0,
    ];
    (m.map(|v: f64| v as f32), [y_off as f32, 0.5, 0.5])
}

/// Largest rectangle with the video's shape that fits in the window,
/// centred. Returns `(x, y, width, height)` in window pixels. The leftover
/// bars stay black.
pub fn letterbox(window: (i32, i32), video: (u32, u32)) -> (i32, i32, i32, i32) {
    let (ww, wh) = (window.0.max(1) as i64, window.1.max(1) as i64);
    let (vw, vh) = (video.0.max(1) as i64, video.1.max(1) as i64);
    // Compare shapes without division: window wider than video?
    let (w, h) = if ww * vh > wh * vw {
        (wh * vw / vh, wh)
    } else {
        (ww, ww * vh / vw)
    };
    (
        ((ww - w) / 2) as i32,
        ((wh - h) / 2) as i32,
        w as i32,
        h as i32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert(matrix: Matrix, full: bool, yuv: [f32; 3]) -> [f32; 3] {
        let (m, off) = yuv_to_rgb(matrix, full);
        let d = [yuv[0] - off[0], yuv[1] - off[1], yuv[2] - off[2]];
        [0, 1, 2].map(|row| m[row] * d[0] + m[3 + row] * d[1] + m[6 + row] * d[2])
    }

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.005)
    }

    #[test]
    fn limited_range_black_and_white() {
        let b = |v: f32| v / 255.0;
        for m in [Matrix::Bt601, Matrix::Bt709] {
            assert!(close(
                convert(m, false, [b(16.), b(128.), b(128.)]),
                [0., 0., 0.]
            ));
            assert!(close(
                convert(m, false, [b(235.), b(128.), b(128.)]),
                [1., 1., 1.]
            ));
        }
    }

    #[test]
    fn full_range_grey_stays_grey() {
        assert!(close(
            convert(Matrix::Bt709, true, [0.5, 0.5, 0.5]),
            [0.5, 0.5, 0.5]
        ));
    }

    #[test]
    fn bt709_pure_red() {
        // Pure red, encoded by the BT.709 rules: Y = 0.2126 of the 219-step
        // range above 16; U and V are scaled differences from Y around 128.
        let y = (16.0 + 219.0 * 0.2126) / 255.0;
        let u = (128.0 - 224.0 * 0.2126 / 1.8556) / 255.0;
        let v = (128.0 + 224.0 * 0.5) / 255.0;
        assert!(close(
            convert(Matrix::Bt709, false, [y, u, v]),
            [1., 0., 0.]
        ));
    }

    #[test]
    fn letterbox_wide_window_gets_side_bars() {
        assert_eq!(letterbox((2000, 1000), (1920, 1080)), (111, 0, 1777, 1000));
    }

    #[test]
    fn letterbox_tall_window_gets_top_and_bottom_bars() {
        assert_eq!(letterbox((1000, 2000), (1000, 500)), (0, 750, 1000, 500));
    }

    #[test]
    fn letterbox_same_shape_fills_window() {
        assert_eq!(letterbox((1366, 768), (2732, 1536)), (0, 0, 1366, 768));
    }
}
