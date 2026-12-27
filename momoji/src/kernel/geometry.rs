#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenOrientation {
    Portrait0,
    Landscape90,
    Portrait180,
    Landscape270,
}

pub const SCREEN_ORIENTATION_DEFAULT: ScreenOrientation = ScreenOrientation::Landscape90;

impl ScreenOrientation {
    pub const ALL: [Self; 4] = [
        Self::Portrait0,
        Self::Landscape90,
        Self::Portrait180,
        Self::Landscape270,
    ];

    pub fn degrees(self) -> u16 {
        match self {
            Self::Portrait0 => 0,
            Self::Landscape90 => 90,
            Self::Portrait180 => 180,
            Self::Landscape270 => 270,
        }
    }

    pub fn from_degrees(deg: u16) -> Option<Self> {
        match deg {
            0 => Some(Self::Portrait0),
            90 => Some(Self::Landscape90),
            180 => Some(Self::Portrait180),
            270 => Some(Self::Landscape270),
            _ => None,
        }
    }

    pub fn jp_label(self) -> &'static str {
        match self {
            Self::Portrait0 => "縦 0°",
            Self::Landscape90 => "横 90°",
            Self::Portrait180 => "縦 180°",
            Self::Landscape270 => "横 270°",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Portrait0 => Self::Landscape90,
            Self::Landscape90 => Self::Portrait180,
            Self::Portrait180 => Self::Landscape270,
            Self::Landscape270 => Self::Portrait0,
        }
    }

    pub fn is_landscape(self) -> bool {
        matches!(self, Self::Landscape90 | Self::Landscape270)
    }

    pub fn logical_size(self, native_w: usize, native_h: usize) -> (usize, usize) {
        if self.is_landscape() {
            (native_h, native_w)
        } else {
            (native_w, native_h)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RectF {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl RectF {
    pub const fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn width(self) -> f32 {
        (self.right - self.left).max(0.0)
    }

    pub fn height(self) -> f32 {
        (self.bottom - self.top).max(0.0)
    }

    pub fn center_x(self) -> f32 {
        (self.left + self.right) * 0.5
    }

    pub fn center_y(self) -> f32 {
        (self.top + self.bottom) * 0.5
    }

    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.left && x <= self.right && y >= self.top && y <= self.bottom
    }
}
