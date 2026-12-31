//! Screen bins: per 32×32 bin of the view, the ordered indices of the items that touch it.
//!
//! The GPU compositor walks a pixel's bin list instead of every item in the frame. The bins are
//! built on the CPU, which also composes from them ([`super::cpu::compose_binned`]) to show that
//! binning changes nothing about the image.

use super::item::{DrawItem, FrameSource, MapTable};
use super::{Rect, SceneError, BIN_SIZE};

/// Item lists per bin, row-major, bins of [`BIN_SIZE`] pixels from the
/// view's top-left; the last column and row may be partial.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bins {
    view: Rect,
    items: usize,
    cols: u32,
    rows: u32,
    ranges: Vec<u32>,
    entries: Vec<u32>,
}

impl Bins {
    /// The view the bins cover.
    pub fn view(&self) -> Rect {
        self.view
    }

    /// Number of items in the list the bins were built from.
    pub fn item_count(&self) -> usize {
        self.items
    }

    /// Number of bin columns.
    pub fn cols(&self) -> u32 {
        self.cols
    }

    /// Number of bin rows.
    pub fn rows(&self) -> u32 {
        self.rows
    }

    /// Item indices touching bin `(col, row)`, in list order.
    pub fn list(&self, col: u32, row: u32) -> &[u32] {
        let bin = (row * self.cols + col) as usize;
        &self.entries[self.ranges[bin] as usize..self.ranges[bin + 1] as usize]
    }

    /// Prefix-sum offsets into `entries`, length `cols * rows + 1`.
    pub fn ranges(&self) -> &[u32] {
        &self.ranges
    }

    /// Flat per-bin item indices indexed by `ranges`.
    pub fn entries(&self) -> &[u32] {
        &self.entries
    }

    /// Consumes the bins and returns `(ranges, entries)`.
    pub fn into_parts(self) -> (Vec<u32>, Vec<u32>) {
        (self.ranges, self.entries)
    }

    /// Screen rectangle of bin `(col, row)`, cut to the view.
    pub fn rect(&self, col: u32, row: u32) -> Rect {
        let x = i64::from(self.view.x) + i64::from(col * BIN_SIZE);
        let y = i64::from(self.view.y) + i64::from(row * BIN_SIZE);
        let w = BIN_SIZE.min(self.view.width - col * BIN_SIZE);
        let h = BIN_SIZE.min(self.view.height - row * BIN_SIZE);
        Rect::new(x as i32, y as i32, w, h)
    }
}

/// Bins `items` (already in draw order) over `view`. An item is listed in
/// every bin its drawable area (image ∩ clip ∩ view) overlaps, transparent
/// pixels included. Items are validated as for composing.
pub fn bin<F: FrameSource + ?Sized>(
    items: &[DrawItem],
    frames: &F,
    maps: &MapTable,
    view: Rect,
) -> Result<Bins, SceneError> {
    view.check_view()?;
    let cols = view.width.div_ceil(BIN_SIZE);
    let rows = view.height.div_ceil(BIN_SIZE);
    let bin_count = cols as usize * rows as usize;
    let mut counts = vec![0u32; bin_count];
    let mut bounds: Vec<([u16; 4], u32)> = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let (_, area) = item.resolve(frames, maps, &view).map_err(|e| e.at(index))?;
        let Some(area) = area else { continue };
        // Area lies inside the view, so offsets are in 0..view size.
        let x0 = (i64::from(area.x) - i64::from(view.x)) as u32;
        let y0 = (i64::from(area.y) - i64::from(view.y)) as u32;
        let (c0, c1) = (x0 / BIN_SIZE, (x0 + area.width - 1) / BIN_SIZE);
        let (r0, r1) = (y0 / BIN_SIZE, (y0 + area.height - 1) / BIN_SIZE);
        bounds.push(([c0 as u16, c1 as u16, r0 as u16, r1 as u16], index as u32));
        for r in r0..=r1 {
            let row_base = (r * cols) as usize;
            for c in c0..=c1 {
                counts[row_base + c as usize] += 1;
            }
        }
    }
    let mut ranges = Vec::with_capacity(bin_count + 1);
    let mut total = 0u32;
    ranges.push(0);
    for count in &mut counts {
        let start = total;
        total += *count;
        *count = start;
        ranges.push(total);
    }
    let mut entries = vec![0u32; total as usize];
    for ([c0, c1, r0, r1], index) in bounds {
        for r in u32::from(r0)..=u32::from(r1) {
            let row_base = (r * cols) as usize;
            for c in u32::from(c0)..=u32::from(c1) {
                let cursor = &mut counts[row_base + c as usize];
                entries[*cursor as usize] = index;
                *cursor += 1;
            }
        }
    }
    Ok(Bins {
        view,
        items: items.len(),
        cols,
        rows,
        ranges,
        entries,
    })
}

#[cfg(test)]
mod tests {
    use super::super::item::{FrameId, FrameImage};
    use super::*;

    fn solid(width: u32, height: u32) -> FrameImage {
        FrameImage {
            width,
            height,
            pixels: vec![1; (width * height) as usize],
        }
    }

    fn item_in(frame: u32, x: i32, y: i32, clip: Rect) -> DrawItem {
        let mut item = DrawItem::new(FrameId(frame), x, y);
        item.clip = clip;
        item
    }

    #[test]
    fn csr_ordering_and_multi_bin_span() {
        let frames = vec![solid(8, 8), solid(4, 4), solid(40, 20)];
        let maps = MapTable::new();
        let view = Rect::new(-8, 4, 70, 50);
        let items = [
            item_in(0, 20, 32, view),
            item_in(1, -8, 4, view),
            item_in(1, 200, 200, view),
            item_in(2, 20, 40, view),
        ];
        let bins = bin(&items, &frames, &maps, view).unwrap();
        assert_eq!(bins.view(), view);
        assert_eq!(bins.item_count(), 4);
        assert_eq!((bins.cols(), bins.rows()), (3, 2));

        let expected: [[&[u32]; 3]; 2] = [[&[0, 1], &[0], &[]], [&[0, 3], &[0, 3], &[3]]];
        assert_eq!(
            bins.ranges().len(),
            (bins.cols() * bins.rows() + 1) as usize
        );
        assert_eq!(bins.ranges()[0], 0);
        assert_eq!(*bins.ranges().last().unwrap(), bins.entries().len() as u32);
        for (r, row) in expected.iter().enumerate() {
            for (c, &want) in row.iter().enumerate() {
                assert_eq!(bins.list(c as u32, r as u32), want, "bin ({c}, {r})");
                let b = r * bins.cols() as usize + c;
                let lo = bins.ranges()[b] as usize;
                let hi = bins.ranges()[b + 1] as usize;
                assert_eq!(&bins.entries()[lo..hi], want);
            }
        }

        let want_ranges = bins.ranges().to_vec();
        let want_entries = bins.entries().to_vec();
        let (ranges, entries) = bins.into_parts();
        assert_eq!(ranges, want_ranges);
        assert_eq!(entries, want_entries);
    }

    #[test]
    fn csr_edge_clipping() {
        let frames = vec![solid(10, 10), solid(40, 40)];
        let maps = MapTable::new();
        let view = Rect::new(0, 0, 64, 64);
        let items = [
            item_in(0, -5, 0, view),
            item_in(0, 60, 60, view),
            item_in(1, 16, 16, Rect::new(32, 0, 32, 32)),
            item_in(0, -10, 0, view),
            item_in(0, 64, 0, view),
        ];
        let bins = bin(&items, &frames, &maps, view).unwrap();
        assert_eq!(bins.list(0, 0), &[0]);
        assert_eq!(bins.list(1, 0), &[2]);
        assert_eq!(bins.list(0, 1), &[] as &[u32]);
        assert_eq!(bins.list(1, 1), &[1]);
        assert_eq!(bins.ranges(), &[0, 1, 2, 2, 3]);
        assert_eq!(bins.entries(), &[0, 2, 1]);
    }

    #[test]
    fn csr_empty_scene_and_empty_view() {
        let frames = vec![solid(4, 4)];
        let maps = MapTable::new();
        let view = Rect::new(0, 0, 64, 32);
        let empty = bin(&[], &frames, &maps, view).unwrap();
        assert_eq!((empty.cols(), empty.rows()), (2, 1));
        assert_eq!(empty.item_count(), 0);
        assert_eq!(empty.list(0, 0), &[] as &[u32]);
        assert_eq!(empty.list(1, 0), &[] as &[u32]);
        assert_eq!(empty.into_parts(), (vec![0, 0, 0], Vec::new()));

        let items = [item_in(0, 0, 0, Rect::new(0, 0, 64, 64))];
        for zero_view in [Rect::new(0, 0, 0, 32), Rect::new(0, 0, 32, 0)] {
            let bins = bin(&items, &frames, &maps, zero_view).unwrap();
            assert_eq!(bins.cols() * bins.rows(), 0);
            assert_eq!(bins.item_count(), 1);
            assert_eq!(bins.ranges(), &[0]);
            assert!(bins.entries().is_empty());
            assert_eq!(bins.into_parts(), (vec![0], Vec::new()));
        }
    }
}
