//! 64×64 source-pixel grid. Each zlib record contains a big-endian grid
//! index and tightly packed NV12, clipped at the right and bottom edges.
use crate::native::Frame;
use miniz_oxide::{deflate::compress_to_vec_zlib, inflate::decompress_to_vec_zlib_with_limit};
use std::{cmp::Reverse, sync::Arc};

const SIDE: usize = 64;
const MAX_TILES: usize = 16;
const MAX_RAW: usize = MAX_TILES * (2 + SIDE * SIDE * 3 / 2);
// Bound session-thread work independently of the display size.
const SLICE: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Grid {
    width: usize,
    height: usize,
}

impl Grid {
    fn new(frame: &Frame) -> Option<Self> {
        (frame.bytes.len() == Frame::size(frame.width, frame.height)?).then_some(Self {
            width: frame.width as usize,
            height: frame.height as usize,
        })
    }

    fn count(self) -> usize {
        self.width.div_ceil(SIDE) * self.height.div_ceil(SIDE)
    }

    fn tile(self, index: usize) -> Option<Tile> {
        if index >= self.count() {
            return None;
        }
        let columns = self.width.div_ceil(SIDE);
        let x = index % columns * SIDE;
        let y = index / columns * SIDE;
        Some(Tile {
            grid: self,
            x,
            y,
            w: SIDE.min(self.width - x),
            h: SIDE.min(self.height - y),
        })
    }
}

#[derive(Clone, Copy)]
struct Tile {
    grid: Grid,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

impl Tile {
    fn rows(self) -> impl Iterator<Item = std::ops::Range<usize>> {
        let y = self.y..self.y + self.h;
        let uv = self.grid.height + self.y / 2;
        y.chain(uv..uv + self.h / 2).map(move |row| {
            let start = row * self.grid.width + self.x;
            start..start + self.w
        })
    }

    fn pack(self, frame: &Frame, out: &mut Vec<u8>) {
        for range in self.rows() {
            out.extend_from_slice(&frame.bytes[range]);
        }
    }

    // Prefer glyphs with strong strokes on flat backgrounds. Photographic
    // texture, flat areas and noise should not consume the small byte budget.
    fn strokes(self, nv12: &[u8]) -> usize {
        let mut edges = 0;
        let mut flat = 0;
        let y = &nv12[..self.w * self.h];
        for row in y.chunks_exact(self.w) {
            for pair in row.windows(2) {
                let delta = pair[0].abs_diff(pair[1]);
                edges += usize::from(delta >= 48);
                flat += usize::from(delta <= 5);
            }
        }
        if flat * 2 >= y.len() && edges >= 4 {
            edges
        } else {
            0
        }
    }
}

// Previous source pixels are never cached. An unchanged tile saves a
// stroke scan, but it may still need repair on a new lossy decode.
#[derive(Clone, Copy)]
struct Signature {
    crc: u32,
    strokes: usize,
}

#[derive(Default)]
pub(super) struct History {
    grid: Option<Grid>,
    tiles: Vec<Signature>,
}

pub(super) struct Scan {
    frame: Frame,
    grid: Grid,
    signatures: Vec<Signature>,
    best: Vec<(bool, Reverse<usize>, usize)>,
    scratch: Vec<u8>,
}

impl Scan {
    pub fn new(frame: Frame) -> Option<Self> {
        let grid = Grid::new(&frame)?;
        Some(Self {
            frame,
            grid,
            signatures: Vec::with_capacity(grid.count()),
            best: Vec::with_capacity(MAX_TILES + 1),
            scratch: Vec::with_capacity(SIDE * SIDE * 3 / 2),
        })
    }

    // Commit the new grid only after the entire scan. Aborting on a fresh
    // capture must not leave a mix of signatures from two different screens.
    pub fn advance(&mut self, history: &mut History) -> bool {
        let end = self.grid.count().min(self.signatures.len() + SLICE);
        for index in self.signatures.len()..end {
            let tile = self.grid.tile(index).unwrap();
            self.scratch.clear();
            tile.pack(&self.frame, &mut self.scratch);
            // Change hint only. Pixel messages are authenticated by Wire.
            let crc = crc32fast::hash(&self.scratch);
            let previous = history
                .tiles
                .get(index)
                .filter(|old| history.grid == Some(self.grid) && old.crc == crc);
            let strokes = previous.map_or_else(|| tile.strokes(&self.scratch), |old| old.strokes);
            self.signatures.push(Signature { crc, strokes });
            if strokes > 0 {
                // A new H.264 frame replaces every displayed pixel. Prioritize
                // edits, then use spare capacity to restore unchanged text.
                let key = (previous.is_some(), Reverse(strokes), index);
                let pos = self.best.partition_point(|item| *item < key);
                if pos < MAX_TILES {
                    self.best.insert(pos, key);
                    self.best.truncate(MAX_TILES);
                }
            }
        }
        if end < self.grid.count() {
            return false;
        }
        history.grid = Some(self.grid);
        history.tiles = std::mem::take(&mut self.signatures);
        true
    }

    pub fn encode(&self, limit: usize) -> Option<Vec<u8>> {
        let mut raw = Vec::with_capacity(MAX_RAW);
        let mut ends = Vec::new();
        for &(_, _, index) in &self.best {
            raw.extend_from_slice(&(index as u16).to_be_bytes());
            self.grid.tile(index)?.pack(&self.frame, &mut raw);
            ends.push(raw.len());
        }
        // Drop lower-ranked tiles rather than fragmenting or borrowing
        // bandwidth from the next capture. At most five bounded attempts.
        let mut count = ends.len();
        while count > 0 {
            let bytes = compress_to_vec_zlib(&raw[..ends[count - 1]], 1);
            if bytes.len() <= limit {
                return Some(bytes);
            }
            count /= 2;
        }
        None
    }
}

pub(super) fn apply(frame: &mut Frame, encoded: &[u8]) -> Option<()> {
    let grid = Grid::new(frame)?;
    let raw = decompress_to_vec_zlib_with_limit(encoded, MAX_RAW).ok()?;
    let mut rest = raw.as_slice();
    let mut tiles = Vec::with_capacity(MAX_TILES);
    let mut seen = Vec::with_capacity(MAX_TILES);
    while !rest.is_empty() {
        let index = u16::from_be_bytes(rest.get(..2)?.try_into().ok()?) as usize;
        if tiles.len() >= MAX_TILES || seen.contains(&index) {
            return None;
        }
        let tile = grid.tile(index)?;
        let (data, tail) = rest[2..].split_at_checked(tile.w * tile.h * 3 / 2)?;
        // The last video delta could have been lost. Do not paste a region
        // from a visibly different scene over a matching-size decode.
        let error: usize = tile
            .rows()
            .zip(data.chunks_exact(tile.w))
            .map(|(range, src)| {
                frame.bytes[range]
                    .iter()
                    .zip(src)
                    .map(|(a, b)| a.abs_diff(*b) as usize)
                    .sum::<usize>()
            })
            .sum();
        if error > 16 * data.len() {
            return None;
        }
        tiles.push((tile, data));
        seen.push(index);
        rest = tail;
    }
    if tiles.is_empty() {
        return None;
    }
    // Validate all records before updating any pixel. If presentation still
    // owns the buffer, skip the enhancement instead of copying a 4K frame.
    let dst = Arc::get_mut(&mut frame.bytes)?;
    for (tile, data) in tiles {
        for (range, src) in tile.rows().zip(data.chunks_exact(tile.w)) {
            dst[range].copy_from_slice(src);
        }
    }
    Some(())
}
