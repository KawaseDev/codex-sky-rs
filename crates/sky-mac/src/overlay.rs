//! Embedded visual/audio assets, 240 Hz Verlet `FogCursorAnimation`,
//! curved Bezier `CursorMotionPath`, arrival timing, and squash/stretch kinematics.

/// Total number of embedded Lens animation sequence PNG frames.
pub const LENS_FRAME_COUNT: usize = 45;

/// Fixed physics simulation rate (`240 Hz`) for `FogCursorAnimation`.
pub const SIMULATION_HZ: f64 = 240.0;
pub const FIXED_DT: f64 = 1.0 / SIMULATION_HZ;

/// All 45 embedded `LensSequence/Lens_frame_00.png` .. `Lens_frame_44.png` PNG frames.
pub const LENS_SEQUENCE_FRAMES: [&[u8]; LENS_FRAME_COUNT] = [
    include_bytes!("../assets/LensSequence/Lens_frame_00.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_01.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_02.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_03.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_04.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_05.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_06.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_07.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_08.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_09.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_10.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_11.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_12.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_13.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_14.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_15.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_16.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_17.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_18.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_19.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_20.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_21.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_22.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_23.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_24.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_25.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_26.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_27.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_28.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_29.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_30.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_31.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_32.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_33.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_34.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_35.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_36.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_37.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_38.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_39.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_40.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_41.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_42.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_43.png"),
    include_bytes!("../assets/LensSequence/Lens_frame_44.png"),
];

/// Embedded `Appshot.wav` shutter sound effect.
pub const APPSHOT_WAV: &[u8] = include_bytes!("../assets/Appshot.wav");

/// Embedded tray SVG icons.
pub const ICON_COMPUTER_USE_SVG: &[u8] = include_bytes!("../assets/icons/computer-use.svg");
pub const ICON_COMPUTER_HISTORY_SVG: &[u8] =
    include_bytes!("../assets/icons/computer-history.svg");
pub const ICON_COMPUTER_HISTORY_PAUSE_SVG: &[u8] =
    include_bytes!("../assets/icons/computer-history-pause.svg");
pub const ICON_COMPUTER_HISTORY_RESUME_SVG: &[u8] =
    include_bytes!("../assets/icons/computer-history-resume.svg");

/// Curved cubic Bezier path for natural cursor travel across the screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CursorMotionPath {
    pub p0: (f64, f64),
    pub p1: (f64, f64),
    pub p2: (f64, f64),
    pub p3: (f64, f64),
    pub duration_secs: f64,
}

impl CursorMotionPath {
    /// Construct a smooth curved Bezier path between `start` and `end`.
    pub fn between(start: (f64, f64), end: (f64, f64)) -> Self {
        let dx = end.0 - start.0;
        let dy = end.1 - start.1;
        let dist = (dx * dx + dy * dy).sqrt();

        // Gentle perpendicular arc proportional to distance, capped at 90 pt.
        let arc = (dist * 0.14).min(90.0);
        let (nx, ny) = if dist > 1e-6 {
            (-dy / dist, dx / dist)
        } else {
            (0.0, 0.0)
        };

        let p1 = (
            start.0 + dx * 0.30 + nx * arc,
            start.1 + dy * 0.30 + ny * arc,
        );
        let p2 = (
            start.0 + dx * 0.72 + nx * arc * 0.65,
            start.1 + dy * 0.72 + ny * arc * 0.65,
        );

        let duration_secs = (0.14 + (dist / 2200.0) * 0.36).clamp(0.12, 0.55);

        Self {
            p0: start,
            p1,
            p2,
            p3: end,
            duration_secs,
        }
    }

    /// Evaluate eased cubic Bezier position at normalized progress `t in [0.0, 1.0]`.
    pub fn sample(&self, t: f64) -> (f64, f64) {
        let u = ease_in_out_cubic(t.clamp(0.0, 1.0));
        let inv = 1.0 - u;
        let b0 = inv * inv * inv;
        let b1 = 3.0 * inv * inv * u;
        let b2 = 3.0 * inv * u * u;
        let b3 = u * u * u;

        (
            b0 * self.p0.0 + b1 * self.p1.0 + b2 * self.p2.0 + b3 * self.p3.0,
            b0 * self.p0.1 + b1 * self.p1.1 + b2 * self.p2.1 + b3 * self.p3.1,
        )
    }

    /// Evaluate tangent vector at normalized progress `t in [0.0, 1.0]`.
    pub fn tangent(&self, t: f64) -> (f64, f64) {
        let u = ease_in_out_cubic(t.clamp(0.0, 1.0));
        let inv = 1.0 - u;
        let tx = 3.0 * inv * inv * (self.p1.0 - self.p0.0)
            + 6.0 * inv * u * (self.p2.0 - self.p1.0)
            + 3.0 * u * u * (self.p3.0 - self.p2.0);
        let ty = 3.0 * inv * inv * (self.p1.1 - self.p0.1)
            + 6.0 * inv * u * (self.p2.1 - self.p1.1)
            + 3.0 * u * u * (self.p3.1 - self.p2.1);
        (tx, ty)
    }
}

fn ease_in_out_cubic(t: f64) -> f64 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// Squash-and-stretch transform produced by `FogCursorAnimation::scoot_stretch`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScootStretch {
    /// Stretch factor along motion direction (`>= 1.0`).
    pub scale_x: f64,
    /// Squash factor perpendicular to motion direction (`<= 1.0`, area-preserving `1 / scale_x`).
    pub scale_y: f64,
    /// Heading angle in radians (`atan2(vy, vx)`).
    pub angle_rad: f64,
}

/// 240 Hz Verlet spring cursor overlay animator matching macOS `FogCursorAnimation`.
#[derive(Debug, Clone)]
pub struct FogCursorAnimation {
    position: (f64, f64),
    prev_position: (f64, f64),
    target: (f64, f64),
    stiffness: f64,
    damping: f64,
    path: Option<CursorMotionPath>,
    path_elapsed_secs: f64,
    accumulator_secs: f64,
    arrival_distance_epsilon: f64,
    arrival_speed_epsilon: f64,
}

impl FogCursorAnimation {
    pub fn new(initial: (f64, f64)) -> Self {
        Self {
            position: initial,
            prev_position: initial,
            target: initial,
            stiffness: 420.0,
            damping: 0.86,
            path: None,
            path_elapsed_secs: 0.0,
            accumulator_secs: 0.0,
            arrival_distance_epsilon: 2.5,
            arrival_speed_epsilon: 30.0,
        }
    }

    pub fn position(&self) -> (f64, f64) {
        self.position
    }

    pub fn target(&self) -> (f64, f64) {
        self.target
    }

    pub fn velocity(&self) -> (f64, f64) {
        (
            (self.position.0 - self.prev_position.0) * SIMULATION_HZ,
            (self.position.1 - self.prev_position.1) * SIMULATION_HZ,
        )
    }

    /// Begin moving along a curved Bezier path to `destination`.
    pub fn move_to(&mut self, destination: (f64, f64)) {
        let path = CursorMotionPath::between(self.position, destination);
        self.set_path(path);
    }

    /// Assign an explicit `CursorMotionPath`.
    pub fn set_path(&mut self, path: CursorMotionPath) {
        self.target = path.p3;
        self.path = Some(path);
        self.path_elapsed_secs = 0.0;
    }

    /// Advance the simulation by `dt_secs` using fixed `240 Hz` Verlet substeps.
    pub fn step(&mut self, dt_secs: f64) {
        if !dt_secs.is_finite() || dt_secs <= 0.0 {
            return;
        }
        self.accumulator_secs += dt_secs.min(0.25);
        while self.accumulator_secs >= FIXED_DT {
            self.step_fixed();
            self.accumulator_secs -= FIXED_DT;
        }
    }

    /// Execute a single `1/240s` Verlet spring integration substep.
    pub fn step_fixed(&mut self) {
        let guide = if let Some(path) = self.path {
            self.path_elapsed_secs += FIXED_DT;
            let t = if path.duration_secs > 1e-6 {
                (self.path_elapsed_secs / path.duration_secs).clamp(0.0, 1.0)
            } else {
                1.0
            };
            path.sample(t)
        } else {
            self.target
        };

        let vx = (self.position.0 - self.prev_position.0) * self.damping;
        let vy = (self.position.1 - self.prev_position.1) * self.damping;

        let ax = (guide.0 - self.position.0) * self.stiffness;
        let ay = (guide.1 - self.position.1) * self.stiffness;

        let next_x = self.position.0 + vx + ax * FIXED_DT * FIXED_DT;
        let next_y = self.position.1 + vy + ay * FIXED_DT * FIXED_DT;

        self.prev_position = self.position;
        self.position = (next_x, next_y);
    }

    /// Whether the animated cursor has arrived close enough to the final target (`closeEnough`).
    pub fn close_enough(&self) -> bool {
        if let Some(path) = self.path {
            if self.path_elapsed_secs < path.duration_secs * 0.90 {
                return false;
            }
        }
        let dx = self.target.0 - self.position.0;
        let dy = self.target.1 - self.position.1;
        let dist = (dx * dx + dy * dy).sqrt();
        let (vx, vy) = self.velocity();
        let speed = (vx * vx + vy * vy).sqrt();
        dist <= self.arrival_distance_epsilon && speed <= self.arrival_speed_epsilon
    }

    /// Compute velocity-driven squash-and-stretch (`scootStretch`) transform.
    pub fn scoot_stretch(&self) -> ScootStretch {
        let (vx, vy) = self.velocity();
        let speed = (vx * vx + vy * vy).sqrt();
        let stretch = (1.0 + (speed / 2400.0).min(0.45)).clamp(1.0, 1.45);
        let squash = 1.0 / stretch;
        let angle_rad = if speed > 1e-3 { vy.atan2(vx) } else { 0.0 };
        ScootStretch {
            scale_x: stretch,
            scale_y: squash,
            angle_rad,
        }
    }

    /// Select the looping Lens sequence frame index (`0..45`) for `elapsed_secs` at `fps`.
    pub fn lens_frame_index(elapsed_secs: f64, fps: f64) -> usize {
        if !elapsed_secs.is_finite() || elapsed_secs <= 0.0 || !fps.is_finite() || fps <= 0.0 {
            return 0;
        }
        ((elapsed_secs * fps).floor() as usize) % LENS_FRAME_COUNT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

    #[test]
    fn embeds_all_45_lens_png_frames_appshot_wav_and_svgs() {
        assert_eq!(LENS_SEQUENCE_FRAMES.len(), 45);
        for (idx, frame) in LENS_SEQUENCE_FRAMES.iter().enumerate() {
            assert!(
                frame.len() >= 8 && &frame[..8] == PNG_SIGNATURE,
                "Lens_frame_{idx:02}.png is not a valid PNG"
            );
        }

        assert!(APPSHOT_WAV.len() > 44);
        assert_eq!(&APPSHOT_WAV[0..4], b"RIFF");
        assert_eq!(&APPSHOT_WAV[8..12], b"WAVE");

        for svg in [
            ICON_COMPUTER_USE_SVG,
            ICON_COMPUTER_HISTORY_SVG,
            ICON_COMPUTER_HISTORY_PAUSE_SVG,
            ICON_COMPUTER_HISTORY_RESUME_SVG,
        ] {
            let text = std::str::from_utf8(svg).expect("valid utf-8 svg");
            assert!(text.contains("<svg"));
        }
    }

    #[test]
    fn fog_cursor_animates_along_bezier_with_stretch_and_arrives() {
        let mut anim = FogCursorAnimation::new((100.0, 100.0));
        anim.move_to((700.0, 420.0));
        assert!(!anim.close_enough());

        // Mid-flight should have non-trivial velocity and stretch > 1.0
        anim.step(0.12);
        let mid_stretch = anim.scoot_stretch();
        assert!(mid_stretch.scale_x > 1.01);
        assert!(mid_stretch.scale_y < 1.0);
        assert!((mid_stretch.scale_x * mid_stretch.scale_y - 1.0).abs() < 1e-9);

        // Advance enough fixed 240 Hz steps to settle at target
        for _ in 0..40 {
            anim.step(0.05);
        }
        assert!(anim.close_enough());
        let (x, y) = anim.position();
        assert!((x - 700.0).abs() < 2.5);
        assert!((y - 420.0).abs() < 2.5);
    }
}
