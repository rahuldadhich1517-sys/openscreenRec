use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    pub fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

impl Size {
    pub fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    pub fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self { x, y, width, height }
    }

    /// Construct a normalized rectangle from two arbitrary points (e.g. drag start and drag end).
    pub fn from_points(p1: Point, p2: Point) -> Self {
        let left = p1.x.min(p2.x);
        let top = p1.y.min(p2.y);
        let right = p1.x.max(p2.x);
        let bottom = p1.y.max(p2.y);
        Self {
            x: left,
            y: top,
            width: (right - left).max(0) as u32,
            height: (bottom - top).max(0) as u32,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub fn area(&self) -> u64 {
        self.width as u64 * self.height as u64
    }

    pub fn contains_point(&self, p: Point) -> bool {
        p.x >= self.x
            && p.x < self.x + self.width as i32
            && p.y >= self.y
            && p.y < self.y + self.height as i32
    }

    pub fn scale(&self, factor: f64) -> Self {
        Self {
            x: (self.x as f64 * factor).round() as i32,
            y: (self.y as f64 * factor).round() as i32,
            width: (self.width as f64 * factor).round() as u32,
            height: (self.height as f64 * factor).round() as u32,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DisplayBounds {
    pub id: String,
    pub name: String,
    pub bounds: Rect,
    pub work_area: Rect,
    pub is_primary: bool,
    pub scale_factor: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rect_from_points_handles_reverse_drag() {
        let p1 = Point::new(100, 200);
        let p2 = Point::new(40, 50);
        let rect = Rect::from_points(p1, p2);
        assert_eq!(rect.x, 40);
        assert_eq!(rect.y, 50);
        assert_eq!(rect.width, 60);
        assert_eq!(rect.height, 150);
    }

    #[test]
    fn test_rect_contains_point() {
        let rect = Rect::new(10, 10, 100, 100);
        assert!(rect.contains_point(Point::new(10, 10)));
        assert!(rect.contains_point(Point::new(50, 50)));
        assert!(!rect.contains_point(Point::new(110, 50)));
        assert!(!rect.contains_point(Point::new(5, 5)));
    }
}
