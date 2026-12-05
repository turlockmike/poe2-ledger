use crate::{ImageGray, Rect};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connectivity {
    Four,
    Eight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComponentStat {
    pub label: u32,
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
    pub area: usize,
}

impl ComponentStat {
    pub fn rect(&self) -> Rect {
        Rect::new(
            self.x as i32,
            self.y as i32,
            self.width as i32,
            self.height as i32,
        )
    }
}

pub fn connected_components(img: &ImageGray, conn: Connectivity) -> (u32, Vec<u32>) {
    let (n, labels, _) = connected_components_with_stats(img, conn);
    (n, labels)
}

/// Connected-component labeling with bounding boxes & pixel areas (label 0 = background).
pub fn connected_components_with_stats(
    img: &ImageGray,
    conn: Connectivity,
) -> (u32, Vec<u32>, Vec<ComponentStat>) {
    let w = img.width;
    let h = img.height;
    let mut labels = vec![0u32; w * h];
    let mut stats = Vec::new();
    if w == 0 || h == 0 {
        return (1, labels, stats);
    }

    let dirs: &[(isize, isize)] = match conn {
        Connectivity::Four => &[(-1, 0), (1, 0), (0, -1), (0, 1)],
        Connectivity::Eight => &[
            (-1, -1),
            (0, -1),
            (1, -1),
            (-1, 0),
            (1, 0),
            (-1, 1),
            (0, 1),
            (1, 1),
        ],
    };

    let mut stack = Vec::new();
    let mut next_label = 1u32;

    for y in 0..h {
        for x in 0..w {
            let idx = y * w + x;
            if img.data[idx] == 0 || labels[idx] != 0 {
                continue;
            }
            let lbl = next_label;
            next_label += 1;
            labels[idx] = lbl;
            stack.push((x, y));

            let mut min_x = x;
            let mut max_x = x;
            let mut min_y = y;
            let mut max_y = y;
            let mut area = 0usize;

            while let Some((cx, cy)) = stack.pop() {
                area += 1;
                if cx < min_x {
                    min_x = cx;
                }
                if cx > max_x {
                    max_x = cx;
                }
                if cy < min_y {
                    min_y = cy;
                }
                if cy > max_y {
                    max_y = cy;
                }
                for &(dx, dy) in dirs {
                    let nx = cx as isize + dx;
                    let ny = cy as isize + dy;
                    if nx >= 0 && ny >= 0 && nx < w as isize && ny < h as isize {
                        let ux = nx as usize;
                        let uy = ny as usize;
                        let nidx = uy * w + ux;
                        if img.data[nidx] != 0 && labels[nidx] == 0 {
                            labels[nidx] = lbl;
                            stack.push((ux, uy));
                        }
                    }
                }
            }

            stats.push(ComponentStat {
                label: lbl,
                x: min_x,
                y: min_y,
                width: max_x - min_x + 1,
                height: max_y - min_y + 1,
                area,
            });
        }
    }

    (next_label, labels, stats)
}

pub fn bounding_rect(img: &ImageGray) -> Rect {
    let mut min_x = usize::MAX;
    let mut min_y = usize::MAX;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut found = false;
    for y in 0..img.height {
        let row = y * img.width;
        for x in 0..img.width {
            if img.data[row + x] != 0 {
                found = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if !found {
        Rect::default()
    } else {
        Rect::new(
            min_x as i32,
            min_y as i32,
            (max_x - min_x + 1) as i32,
            (max_y - min_y + 1) as i32,
        )
    }
}
