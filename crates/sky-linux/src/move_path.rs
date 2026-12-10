use std::time::Duration;

use sky_protocol::Point;

/// Step interval between interpolated pointer motion samples (8 ms).
pub const STEP_INTERVAL: Duration = Duration::from_millis(8);
pub const STEP_INTERVAL_SECS: f64 = 0.008;

/// Compute smooth interpolated pointer path points from `start` to `end`.
///
/// Exact algorithm matching `sky_linux_x64`:
/// - `dist = hypot(dx, dy)`
/// - `total_duration = min(dist / 160.0, 1.0) * 0.08`
/// - `steps = max(1, round(total_duration / 0.008))` (0 distance returns `[end]`)
/// - Linear interpolation clamped to `i16` bounds, always ending at `end`.
pub fn path_points(start: Point, end: Point) -> Vec<Point> {
    let dx = f64::from(end.x) - f64::from(start.x);
    let dy = f64::from(end.y) - f64::from(start.y);
    let dist = dx.hypot(dy);
    if dist == 0.0 {
        return vec![end];
    }

    let total_duration = (dist / 160.0).min(1.0) * 0.08;
    let steps = (total_duration / STEP_INTERVAL_SECS).round().max(1.0) as usize;

    let mut points = Vec::with_capacity(steps);
    for step in 1..=steps {
        if step == steps {
            points.push(end);
        } else {
            let t = (step as f64) / (steps as f64);
            let x = (f64::from(start.x) + dx * t)
                .round()
                .clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16;
            let y = (f64::from(start.y) + dy * t)
                .round()
                .clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16;
            points.push(Point { x, y });
        }
    }
    points
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_distance_returns_end() {
        let p = Point { x: 42, y: 84 };
        assert_eq!(path_points(p, p), vec![p]);
    }

    #[test]
    fn short_distance_produces_proportional_steps() {
        // dist = 80 -> total_duration = 0.5 * 0.08 = 0.04 -> 5 steps
        let pts = path_points(Point { x: 0, y: 0 }, Point { x: 80, y: 0 });
        assert_eq!(pts.len(), 5);
        assert_eq!(pts.first(), Some(&Point { x: 16, y: 0 }));
        assert_eq!(pts.last(), Some(&Point { x: 80, y: 0 }));
    }

    #[test]
    fn long_distance_caps_at_ten_steps() {
        // dist >= 160 -> total_duration = 0.08 -> 10 steps
        let pts = path_points(Point { x: 0, y: 0 }, Point { x: 1000, y: 500 });
        assert_eq!(pts.len(), 10);
        assert_eq!(pts.last(), Some(&Point { x: 1000, y: 500 }));
    }

    #[test]
    fn handles_i16_extremes_without_overflow() {
        let start = Point {
            x: i16::MIN,
            y: i16::MAX,
        };
        let end = Point {
            x: i16::MAX,
            y: i16::MIN,
        };
        let pts = path_points(start, end);
        assert_eq!(pts.len(), 10);
        assert_eq!(pts.last(), Some(&end));
    }
}
