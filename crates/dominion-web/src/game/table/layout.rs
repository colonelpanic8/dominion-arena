//! Table zones in pixels. On wide screens, units follow the window's width and
//! height. In portrait, the board gets the whole width and the log sits below it.

/// Height over width of a full card, a mini (pile: art and name), a landscape and a
/// micro strip.
pub const FULL: f64 = 994.0 / 630.0;
pub const MINI: f64 = 594.0 / 630.0;
pub const WIDE: f64 = 630.0 / 994.0;
pub const MICRO: f64 = 112.0 / 616.0;

/// The right-hand column (the log) and the left one (player bars, basic piles), in vw.
pub const RIGHT_COLUMN: f64 = 23.0;
pub const LEFT_COLUMN: f64 = 15.0;
/// Room for a thin scrollbar, in pixels.
const SCROLLBAR: f64 = 12.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }

    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    /// The CSS placing an absolutely positioned box here.
    pub fn style(&self) -> String {
        format!(
            "left:{:.1}px;top:{:.1}px;width:{:.1}px;height:{:.1}px;",
            self.x, self.y, self.w, self.h
        )
    }

    /// The box a pile stack is drawn in inside its cell.
    fn inset(&self) -> Rect {
        Rect::new(
            self.x + 0.005 * self.w,
            self.y + 0.015 * self.h,
            0.97 * self.w,
            0.97 * self.h,
        )
    }

    /// The box a non-Supply strip is drawn in inside its cell.
    fn strip_inset(&self) -> Rect {
        Rect::new(
            self.x + 0.01 * self.w,
            self.y + 0.03 * self.h,
            0.98 * self.w,
            0.94 * self.h,
        )
    }
}

/// What the layout depends on besides the window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shape {
    pub opponents: usize,
    /// Basic Victory piles and Curses (left column) and basic Treasures (right column).
    pub victory: usize,
    pub treasures: usize,
    pub kingdom: usize,
    /// Landscapes and other wide things (Boons and Hexes).
    pub landscapes: usize,
    /// Non-Supply piles, drawn as micro strips.
    pub non_supply: usize,
    /// An opponent's turn with "move kingdom and play area" on, and nothing for you to
    /// decide: the kingdom drops and their play row goes above it.
    pub lowered: bool,
    /// Someone watching, no seat's: dominion.games' spectator layout, the first
    /// player's hand at the bottom and the active opponent's face up at the top.
    pub spectator: bool,
}

/// A row of cards: where each card's left edge is, its size and its top.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub xs: Vec<f64>,
    pub w: f64,
    pub h: f64,
    pub y: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Geometry {
    /// Units for horizontal ranges and card heights in pixels.
    pub vw: f64,
    pub vh: f64,
    /// Basic piles: the Victory column top to bottom, then the Treasure column.
    pub victory: Vec<Rect>,
    pub treasures: Vec<Rect>,
    /// Kingdom piles, cheapest first: from the bottom row up, left to right.
    pub kingdom: Vec<Rect>,
    pub landscapes: Vec<Rect>,
    pub non_supply: Vec<Rect>,
    pub kingdom_box: Rect,
    /// The play row: cards from `play_x` to `play_right`, their tops at `play_y`.
    pub play_x: f64,
    pub play_right: f64,
    pub play_y: f64,
    pub play_h: f64,
    play_step: f64,
    pub status: Rect,
    /// The centre and bottom of the button row above the status bar, and a button.
    pub buttons_cx: f64,
    pub buttons_bottom: f64,
    pub button: (f64, f64),
    /// The phase-ending button inside the status bar's right end.
    pub end_button: Rect,
    /// The side column of buttons: its right edge and top.
    pub side_right: f64,
    pub side_top: f64,
    pub hand_x: f64,
    pub hand_right: f64,
    pub hand_y: f64,
    pub hand_h: f64,
    pub your_bar: Rect,
    pub your_discard: Rect,
    pub your_deck: Rect,
    pub opponent_bars: Vec<Rect>,
    /// The active opponent's piles, peeking in from the top edge upside down.
    pub opp_discard: Rect,
    pub opp_deck: Rect,
    pub opp_hand_x: f64,
    pub opp_hand_right: f64,
    pub opp_hand_y: f64,
    pub opp_hand_h: f64,
    /// [`Shape::spectator`]: the active opponent's area is drawn the right way up.
    pub spectator: bool,
    /// The tabs and active pane beside or below the board.
    pub side: Rect,
}

/// The buttons in the column at the right ([`Geometry::side_column`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SideColumn {
    pub options: Vec<Rect>,
    pub kept: Vec<Rect>,
    /// Set when the options don't all fit: the box they scroll in, which `options` are
    /// then placed in.
    pub scroll: Option<Rect>,
}

/// The left edges of `n` cards of width `w` between `x0` and `x1`, at most `max_gap`
/// apart, overlapping evenly when they don't fit: centred, or from the left.
pub fn spread(n: usize, w: f64, x0: f64, x1: f64, max_gap: f64, centred: bool) -> Vec<f64> {
    if n == 0 {
        return vec![];
    }
    let room = x1 - x0;
    let gap = if n == 1 {
        0.0
    } else {
        ((room - w * n as f64) / (n - 1) as f64).min(max_gap)
    };
    let total = w * n as f64 + gap * (n - 1) as f64;
    let start = if centred {
        x0 + (room - total) / 2.0
    } else {
        x0
    };
    (0..n).map(|i| start + i as f64 * (w + gap)).collect()
}

impl Geometry {
    /// The hand's cards: `n` stacks, centred, at most 3vh apart.
    pub fn hand_row(&self, n: usize) -> Row {
        let w = self.hand_h / FULL;
        Row {
            xs: spread(n, w, self.hand_x, self.hand_right, 3.0 * self.vh, true),
            w,
            h: self.hand_h,
            y: self.hand_y,
        }
    }

    /// The play row's cards: from the left, each over the last by at least 2vh. Their
    /// tops staggered in groups of three ([`Geometry::play_top`]).
    pub fn play_row(&self, n: usize) -> Row {
        let w = self.play_h / FULL;
        Row {
            xs: spread(n, w, self.play_x, self.play_right, -2.0 * self.vh, false),
            w,
            h: self.play_h,
            y: self.play_y,
        }
    }

    pub fn play_top(&self, i: usize) -> f64 {
        self.play_y + (i % 3) as f64 * self.play_step
    }

    /// The active opponent's hand, centred: overlapping, or 2vh apart when watched with
    /// no backs among them.
    pub fn opp_hand_row(&self, n: usize, backs: bool) -> Row {
        let w = self.opp_hand_h / FULL;
        let gap = if self.spectator && !backs { 2.0 } else { -8.0 };
        Row {
            xs: spread(
                n,
                w,
                self.opp_hand_x,
                self.opp_hand_right,
                gap * self.vh,
                true,
            ),
            w,
            h: self.opp_hand_h,
            y: self.opp_hand_y,
        }
    }

    /// The column of buttons at the right, from the widths and heights of its options and
    /// of the buttons `kept` in view under them. Options that would push those off the
    /// board scroll in the room above them.
    pub fn side_column(&self, options: &[(f64, f64)], kept: &[(f64, f64)]) -> SideColumn {
        let stack = |sizes: &[(f64, f64)], right: f64, top: f64| -> Vec<Rect> {
            let mut y = top;
            let place = |&(w, h): &(f64, f64)| {
                let r = Rect::new(right - w, y, w, h);
                y = r.bottom() + self.vh;
                r
            };
            sizes.iter().map(place).collect()
        };
        let height = |sizes: &[(f64, f64)]| sizes.iter().map(|s| s.1 + self.vh).sum::<f64>();
        let bottom = 99.0 * self.vh;
        let kept_top = self.side_top + height(options);
        if options.is_empty() || kept_top + height(kept) - self.vh <= bottom {
            return SideColumn {
                options: stack(options, self.side_right, self.side_top),
                kept: stack(kept, self.side_right, kept_top),
                scroll: None,
            };
        }
        let kept_top = bottom + self.vh - height(kept);
        let widest = options.iter().map(|s| s.0).fold(0.0, f64::max);
        let edge = (100.0 - RIGHT_COLUMN) * self.vw;
        let right = self.side_right.min(edge - SCROLLBAR);
        let left = right - widest;
        SideColumn {
            options: stack(options, widest, 0.0),
            kept: stack(kept, self.side_right, kept_top),
            scroll: Some(Rect::new(
                left,
                self.side_top,
                edge - left,
                kept_top - self.vh - self.side_top,
            )),
        }
    }

    /// A window of `units` card widths (a landscape counts as three, though it is drawn
    /// two wide): centred over the table, below the kingdom's top or, when a pile is to
    /// be clicked, over the hand.
    pub fn window(&self, units: f64, low: bool) -> Rect {
        let w = (48.0 * self.vw).min(30.0 * self.vh / FULL * (2.0 + 0.8 * units));
        let h = 32.0 * self.vh;
        let x = ((100.0 - RIGHT_COLUMN + LEFT_COLUMN) * self.vw - w) / 2.0;
        let y = if low { 67.0 * self.vh } else { 17.5 * self.vh };
        Rect::new(x, y.min(100.0 * self.vh - h), w, h)
    }

    /// The window a tab opens (the trash, a mat, cards in play off their turn) for
    /// `units` card widths (a landscape counts as two): centred over the table, as wide
    /// as its cards need up to 69.3vw.
    pub fn tab_window(&self, units: f64) -> Rect {
        let need = 30.0 * self.vh / FULL * (2.0 + 0.8 * units);
        let most = 0.9 * (100.0 - RIGHT_COLUMN) * self.vw;
        let x = if need > most {
            self.vw
        } else {
            self.vw + ((99.0 - RIGHT_COLUMN) * self.vw - need) / 2.0
        };
        Rect::new(x, 25.0 * self.vh, need.min(most), 30.0 * self.vh)
    }

    /// A player's cards in play inside their tab's window: from its left, each over the
    /// last by 2vh, and with more than four stacks stepping up, level and down in turn.
    /// The row and each card's top.
    pub fn play_window_row(&self, win: &Rect, n: usize) -> (Row, Vec<f64>) {
        let h = (30.0 * self.vh).min(0.6 * win.h);
        let w = h / FULL;
        let (x0, x1) = (win.x + 0.05 * win.w, win.x + 0.95 * win.w);
        let y = win.y + (win.h - h) / 2.0 + 2.0 * self.vh;
        let step = |i: usize| match n > 4 {
            true => 3.0 * ((i % 3) as f64 - 1.0) * self.vh,
            false => 0.0,
        };
        let tops = (0..n).map(|i| y + step(i)).collect();
        let xs = spread(n, w, x0, x1, -2.0 * self.vh, false);
        (Row { xs, w, h, y }, tops)
    }

    /// The cards inside a window: `n` slots over 5% to 95% of its width, lowered by
    /// `title` of their height for a window with a title bar.
    pub fn window_row(&self, win: &Rect, n: usize, wide: &[bool], title: f64) -> Row {
        let h = (30.0 * self.vh).min(0.6 * win.h);
        let w = h / FULL;
        let units: f64 = (0..n)
            .map(|i| if wide.get(i) == Some(&true) { 2.0 } else { 1.0 })
            .sum();
        let room = 0.9 * win.w;
        let max_gap = 1.5 * self.vh;
        let gap = if n <= 1 {
            0.0
        } else {
            ((room - w * units) / (n - 1) as f64).min(max_gap)
        };
        let total = w * units + gap * n.saturating_sub(1) as f64;
        let mut x = win.x + 0.05 * win.w + (room - total).max(0.0) / 2.0;
        let mut xs = vec![];
        for i in 0..n {
            xs.push(x);
            let k = if wide.get(i) == Some(&true) { 2.0 } else { 1.0 };
            x += w * k + gap;
        }
        Row {
            xs,
            w,
            h,
            y: win.y + (win.h - h) / 2.0 + title * h,
        }
    }
}

/// A cell of the kingdom box, in units: (column, row, columns, rows). A pile is one
/// column wide (a pile's width) and one row tall.
type Cell = (f64, f64, f64, f64);

/// One way of arranging the kingdom box: dominion.games' `Layout`, step for step.
#[derive(Default)]
struct Grid {
    cols: f64,
    rows: f64,
    kingdom: Vec<Cell>,
    landscapes: Vec<Cell>,
    strips: Vec<Cell>,
}

impl Grid {
    fn grow(&mut self, c: Cell) -> Cell {
        self.cols = self.cols.max(c.0 + c.2);
        self.rows = self.rows.max(c.1 + c.3);
        c
    }

    fn pile(&mut self, col: f64, row: f64) {
        let c = self.grow((col, row, 1.0, 1.0));
        self.kingdom.push(c);
    }

    fn landscape(&mut self, col: f64, row: f64, w: f64, h: f64) {
        let c = self.grow((col, row, w, h));
        self.landscapes.push(c);
    }

    /// A strip is a fifth of a row tall.
    fn strip(&mut self, col: f64, row: f64) {
        let c = self.grow((col, row, 1.0, 0.2));
        self.strips.push(c);
    }
}

/// The kingdom in `rows` rows filled from the top, strips in the last row's empty
/// cells; landscapes in columns to the right (`up`) or in rows below, strips after
/// them; the strips left over under the grid, `micro_rows` to a column, and then in
/// columns to its right.
fn grid(
    kingdom: usize,
    landscapes: usize,
    strips: usize,
    rows: usize,
    up: bool,
    micro_rows: usize,
) -> Grid {
    let large = rows as f64;
    let mut g = Grid::default();
    let mut left = strips;
    let per_row = (kingdom as f64 / large).ceil();
    let (mut col, mut row) = (0.0, 0.0);
    for _ in 0..kingdom {
        g.pile(col, row);
        col += 1.0;
        if col >= per_row {
            col = 0.0;
            row += 1.0;
        }
    }
    if col <= per_row - 1.0 && col > 0.0 {
        row += 1.0 / 30.0;
        while left > 0 && col <= per_row - 1.0 {
            g.strip(col, row);
            row += 0.25;
            if row >= large {
                col += 1.0;
                row -= 1.0;
            }
            left -= 1;
        }
    }
    if up {
        col = per_row;
        row = 0.0;
        if landscapes == 3 && rows == 2 {
            for _ in 0..landscapes {
                g.landscape(col, row, 1.0, 2.0 / 3.0);
                row += 2.0 / 3.0;
            }
        } else {
            for _ in 0..landscapes {
                g.landscape(col, row, 1.5, 1.0);
                row += 1.0;
                if row >= large {
                    col += 1.5;
                    row = 0.0;
                }
            }
            if landscapes > 0 {
                row += 1.0 / 30.0;
                while left > 0 && row < large {
                    g.strip(col, row);
                    row += 0.25;
                    left -= 1;
                }
            }
        }
    } else {
        col = 0.0;
        row = large;
        for _ in 0..landscapes {
            g.landscape(col, row, 1.0, 2.0 / 3.0);
            col += 1.0;
            if col >= per_row {
                col = 0.0;
                row += 2.0 / 3.0;
            }
        }
        if col > 0.0 {
            let bottom = g.rows;
            row += 4.0 / 45.0;
            while left > 0 && col < per_row {
                g.strip(col, row);
                row += 13.0 / 45.0;
                if row >= bottom {
                    col += 1.0;
                    row -= 26.0 / 45.0;
                }
                left -= 1;
            }
        }
    }
    let (right, bottom) = (g.cols, g.rows);
    col = 0.0;
    row = bottom + 0.025;
    while left > 0 && col < right {
        g.strip(col, row);
        row += 0.25;
        if row >= bottom + micro_rows as f64 / 4.0 {
            col += 1.0;
            row = bottom + 0.025;
        }
        left -= 1;
    }
    col = g.cols;
    row = 0.0;
    while left > 0 {
        g.strip(col, row);
        row += 0.25;
        if row >= g.rows {
            col += 1.0;
            row = 0.0;
        }
        left -= 1;
    }
    g
}

/// The kingdom box's best arrangement, the one giving the tallest pile: piles and
/// landscapes from the bottom row up, left to right, and the strips in the order they
/// were placed.
fn kingdom_layout(shape: &Shape, b: Rect) -> (Vec<Rect>, Vec<Rect>, Vec<Rect>) {
    let mut best: Option<(f64, Grid)> = None;
    for rows in 2..=5usize {
        for up in [true, false] {
            for micro in 0..=5usize {
                let g = grid(
                    shape.kingdom,
                    shape.landscapes,
                    shape.non_supply,
                    rows,
                    up,
                    micro,
                );
                if g.rows == 0.0 || g.cols == 0.0 {
                    continue;
                }
                let unit = (b.h / g.rows).min(b.w / g.cols * MINI);
                if best.as_ref().is_none_or(|(u, _)| unit > *u) {
                    best = Some((unit, g));
                }
            }
        }
    }
    let Some((unit, mut g)) = best else {
        return Default::default();
    };
    let cw = unit / MINI;
    let x0 = b.x + (b.w - g.cols * cw) / 2.0;
    let y0 = b.y + (b.h - g.rows * unit) / 2.0;
    let place = |&(c, r, w, h): &Cell| Rect::new(x0 + c * cw, y0 + r * unit, w * cw, h * unit);
    let from_the_bottom = |a: &Cell, b: &Cell| b.1.total_cmp(&a.1).then(a.0.total_cmp(&b.0));
    g.kingdom.sort_by(from_the_bottom);
    g.landscapes.sort_by(from_the_bottom);
    (
        g.kingdom.iter().map(|c| place(c).inset()).collect(),
        g.landscapes.iter().map(|c| place(c).inset()).collect(),
        g.strips.iter().map(|c| place(c).strip_inset()).collect(),
    )
}

/// The whole table for a window of `width` × `height` pixels.
pub fn geometry(width: f64, height: f64, shape: &Shape) -> Geometry {
    // In portrait the board's 77 columns fill the width. Leave room underneath
    // for the log and cap the card scale so controls still fit across the board.
    let stacked = width < height;
    let (vw, vh) = if stacked {
        let vw = width.max(1.0) / (100.0 - RIGHT_COLUMN);
        (vw, (height * 0.72 / 100.0).min(vw))
    } else {
        (width.max(1.0) / 100.0, height.max(1.0) / 100.0)
    };
    let opps = shape.opponents;
    let base_rows = shape.victory.max(shape.treasures).max(1) as f64;
    let bw = (50.0 * vh / base_rows / MINI).min(7.5 * vw);
    let bh = bw * MINI;
    let bar_h = 5.5 * vh;
    let base_y = if opps > 0 {
        4.5 * vh + opps as f64 * bar_h
    } else {
        0.0
    };
    let column = |x: f64, n: usize| -> Vec<Rect> {
        (0..n)
            .map(|i| Rect::new(x, base_y + i as f64 * bh, bw, bh).inset())
            .collect()
    };
    let victory = column(0.0, shape.victory);
    let treasures = column(bw, shape.treasures);

    let r = (LEFT_COLUMN * vw).min(2.0 * bw);
    // A phone's bars are small for a name, counters and a rating: there they are as wide as
    // the piles between them.
    let bar_w = if stacked { r.max(12.5 * vw) } else { 12.5 * vw };
    let right = (100.0 - RIGHT_COLUMN) * vw;
    let spec = shape.spectator;
    let top = match (shape.lowered, opps > 0, spec) {
        (_, false, _) => 3.5,
        (true, true, true) => 46.0,
        (true, true, false) => 38.0,
        (false, true, true) => 22.0,
        (false, true, false) => 10.0,
    };
    // Spectators have a shorter front hand, leaving more room above the prompt.
    let status_top = if spec { 70.0 } else { 66.0 };
    let status_y = status_top * vh;
    let kingdom_height = match (shape.lowered && opps > 0, spec) {
        (true, _) => status_top - 1.0 - top,
        (false, true) => 27.0,
        (false, false) => 35.0,
    };
    let kingdom_box = Rect::new(r, top * vh, right - r, kingdom_height * vh);
    let (kingdom, landscapes, non_supply) = kingdom_layout(shape, kingdom_box);

    let play_h = if spec { 17.0 } else { 19.0 } * vh;
    let (play_y, play_bottom) = match (shape.lowered && opps > 0, spec) {
        (true, true) => (22.0 * vh, kingdom_box.y),
        (true, false) => (10.0 * vh, kingdom_box.y),
        (false, _) => (kingdom_box.bottom() + vh, status_y),
    };
    let play_step = ((play_bottom - vh - play_y - play_h) / 2.0).clamp(0.0, 4.0 * vh);
    let hand_h = if spec { 20.0 } else { 24.5 } * vh;
    // Watched, the active opponent's piles and hand lie face up below the top edge.
    let opp_y = if spec { 4.0 } else { -10.0 } * vh;
    let your_card_h = (18.0 * vh).min(7.25 * vw * FULL);
    let your_card_w = your_card_h / FULL;
    let your_bar_y = (if stacked { 75.0 } else { 79.5 } * vh).max(base_y + base_rows * bh);
    let your_piles_y = your_bar_y + 6.5 * vh;
    let opp_card_h = 17.0 * vh;
    let opp_card_w = opp_card_h / FULL;
    Geometry {
        vw,
        vh,
        victory,
        treasures,
        kingdom,
        landscapes,
        non_supply,
        kingdom_box,
        play_x: 16.0 * vw,
        play_right: 76.0 * vw,
        play_y,
        play_h,
        play_step,
        status: Rect::new(15.0 * vw, status_y, 56.0 * vw, 8.0 * vh),
        buttons_cx: 43.0 * vw,
        buttons_bottom: status_y - vh,
        button: (21.0 * vh, 7.0 * vh),
        end_button: Rect::new(
            70.0 * vw - 21.0 * vh,
            status_y + 0.5 * vh,
            21.0 * vh,
            7.0 * vh,
        ),
        side_right: 76.0 * vw,
        side_top: 40.0 * vh,
        hand_x: 16.0 * vw,
        hand_right: 76.0 * vw,
        hand_y: 99.0 * vh - hand_h,
        hand_h,
        your_bar: Rect::new(0.0, your_bar_y, bar_w, 6.0 * vh),
        your_discard: Rect::new(0.5 * vw, your_piles_y, your_card_w, your_card_h),
        your_deck: Rect::new(
            1.0 * vw + your_card_w,
            your_piles_y,
            your_card_w,
            your_card_h,
        ),
        opponent_bars: (0..opps)
            .map(|i| Rect::new(0.0, 4.0 * vh + i as f64 * bar_h, bar_w, bar_h))
            .collect(),
        opp_discard: Rect::new(16.0 * vw, opp_y, opp_card_w, opp_card_h),
        opp_deck: Rect::new(16.5 * vw + opp_card_w, opp_y, opp_card_w, opp_card_h),
        opp_hand_x: 17.0 * vw + 36.0 * vh / FULL,
        opp_hand_right: 76.0 * vw,
        opp_hand_y: if spec { 3.5 } else { -12.0 } * vh,
        opp_hand_h: if spec { 18.0 } else { 20.0 } * vh,
        spectator: spec,
        side: if stacked {
            Rect::new(0.0, 100.0 * vh, width, height - 100.0 * vh)
        } else {
            Rect::new(right, 0.0, RIGHT_COLUMN * vw, 100.0 * vh)
        },
    }
}

/// Where the `i`th of `n` cards set aside for a pile or landscape drawn at `on` lies on
/// it, as dominion.games insets them: Riverboat's card low on its pile's right
/// (`NON_SUPPLY_CARD`), Way of the Mouse's centred on its landscape's right
/// (`MouseZone`), Druid's Boons stacked down its pile's right (`DruidBoonZone`).
pub fn inset(on: Rect, landscape_host: bool, landscape_card: bool, i: usize, n: usize) -> Rect {
    let w = 0.3 * on.w;
    let x = on.x + 0.6 * on.w;
    if landscape_card {
        let h = w * WIDE;
        let (top, bottom) = (0.2 * on.h, 0.8 * on.h);
        let gap = if n > 1 {
            (h / 4.0).min((bottom - top - h * n as f64) / (n - 1) as f64)
        } else {
            0.0
        };
        return Rect::new(x, on.y + top + (h + gap) * i as f64, w, h);
    }
    let h = w * MINI;
    let y = if landscape_host {
        (0.8 * on.h - h) / 2.0
    } else {
        on.h - (1.7 + i as f64) * h
    };
    Rect::new(x, on.y + y, w, h)
}

/// The other cards of a studied card's pile, in rows aligned beside its left edge.
pub fn study_members(n: usize, study_x: f64, vh: f64) -> Vec<Rect> {
    let gap = 0.02 * vh;
    let room = study_x - 2.0 * gap;
    let size = |rows: usize| (0.25 * vh).min((0.96 * vh - gap * (rows - 1) as f64) / rows as f64);
    let mut rows = 1;
    while rows < n {
        let cols = n.div_ceil(rows);
        if cols as f64 * (size(rows) / FULL + gap) - gap <= room || size(rows + 1) < 0.15 * vh {
            break;
        }
        rows += 1;
    }
    let cols = n.div_ceil(rows).max(1);
    let h = size(rows);
    let w = h / FULL;
    let step = if cols > 1 {
        ((room.max(w) - w) / (cols - 1) as f64).min(w + gap)
    } else {
        0.0
    };
    let top = (vh - rows as f64 * (h + gap) + gap) / 2.0;
    (0..n)
        .map(|i| {
            let (row, col) = (i / cols, i % cols);
            let row_len = cols.min(n - row * cols);
            let row_w = w + (row_len - 1) as f64 * step;
            let left = gap + (room - row_w).max(0.0);
            Rect::new(left + col as f64 * step, top + row as f64 * (h + gap), w, h)
        })
        .collect()
}

/// Where a hovered card preview sits on screen: beside the side column's left edge (or
/// above it in the stacked portrait layout) when the pointer is inside the side pane so
/// it never covers the log, else beside the pointer. Kept inside the viewport with a
/// small margin to spare.
pub fn hover_card_rect(at: (f64, f64), landscape: bool, side: Rect, viewport: (f64, f64)) -> Rect {
    let (x, y) = at;
    let (vw, vh) = viewport;
    let margin = 8.0;
    let ratio = if landscape { WIDE } else { FULL };
    let base_w: f64 = if landscape { 420.0 } else { 280.0 };
    let max_w = (vw - 2.0 * margin).max(1.0);
    let max_h = (vh - 2.0 * margin).max(1.0);
    let w = base_w.min(max_w).min(max_h / ratio);
    let h = w * ratio;
    let (left, top) = if side.x > 0.0 && x >= side.x {
        (side.x - 12.0 - w, y - h / 2.0)
    } else if side.y > 0.0 && y >= side.y {
        (x - w / 2.0, side.y - 12.0 - h)
    } else if x + 18.0 + w <= vw - margin {
        (x + 18.0, y - h / 2.0)
    } else {
        (x - 18.0 - w, y - h / 2.0)
    };
    let left = left.min(vw - w - margin).max(margin);
    let top = top.min(vh - h - margin).max(margin);
    Rect::new(left, top, w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(kingdom: usize, landscapes: usize, non_supply: usize) -> Shape {
        Shape {
            opponents: 1,
            victory: 4,
            treasures: 3,
            kingdom,
            landscapes,
            non_supply,
            lowered: false,
            spectator: false,
        }
    }

    fn overlaps(a: &Rect, b: &Rect) -> bool {
        a.x < b.right() - 0.5
            && b.x < a.right() - 0.5
            && a.y < b.bottom() - 0.5
            && b.y < a.bottom() - 0.5
    }

    #[test]
    fn the_other_half_of_a_split_pile_sits_beside_the_studied_card() {
        for (vw, vh) in [(1920.0, 1080.0), (2560.0, 1080.0)] {
            let study_x = (vw - 0.675 * vh / FULL) / 2.0;
            let cards = study_members(1, study_x, vh);
            assert_eq!(cards.len(), 1);
            assert!((study_x - cards[0].right() - 0.02 * vh).abs() < 0.01);
        }
    }

    #[test]
    fn a_pile_of_fifteen_studied_sits_in_rows_side_by_side() {
        for (vw, vh) in [(1920.0, 1080.0), (2560.0, 1440.0), (3000.0, 1200.0)] {
            let w = 0.675 * vh / FULL;
            let study_x = (vw - w) / 2.0;
            let right = study_x - 0.02 * vh;
            let cards = study_members(15, study_x, vh);
            assert!(
                cards
                    .iter()
                    .all(|c| c.x >= 0.0 && c.right() <= right + 0.01)
            );
            for row in cards.chunk_by(|a, b| a.y == b.y) {
                assert!((row.last().unwrap().right() - right).abs() < 0.01);
            }
            assert!(cards.iter().all(|c| c.y >= 0.0 && c.bottom() <= vh));
            for (i, a) in cards.iter().enumerate() {
                for b in &cards[i + 1..] {
                    assert!(!overlaps(a, b), "{vw}x{vh}: {a:?} {b:?}");
                }
            }
        }
    }

    #[test]
    fn ten_piles_are_two_rows_of_five_cheapest_bottom_left() {
        let g = geometry(1920.0, 1080.0, &shape(10, 0, 0));
        assert_eq!(g.kingdom.len(), 10);
        // Cells of 200.5 × 189 (as dominion.games at 1080p), drawn inset.
        assert!(
            (g.kingdom[0].h - 189.0 * 0.97).abs() < 1.0,
            "{:?}",
            g.kingdom[0]
        );
        assert!(g.kingdom[0].y > g.kingdom[5].y);
        assert!(g.kingdom[0].x < g.kingdom[4].x);
        assert!((g.kingdom[0].x - g.kingdom[5].x).abs() < 0.1);
    }

    /// Boxes dominion.games' own `Layout` gives at 1920 × 1080.
    #[test]
    fn the_kingdom_box_is_arranged_as_dominion_games_arranges_it() {
        let near = |r: &Rect, x: f64, y: f64, w: f64, h: f64| {
            let off = [r.x - x, r.y - y, r.w - w, r.h - h];
            assert!(off.iter().all(|d| d.abs() < 0.1), "{r:?}");
        };
        // A partial row is the bottom one: the five cheapest of eleven piles.
        let g = geometry(1920.0, 1080.0, &shape(11, 0, 0));
        near(&g.kingdom[0], 287.4, 299.8, 192.7, 181.7);
        near(&g.kingdom[5], 287.4, 112.5, 192.7, 181.7);
        near(&g.kingdom[10], 1280.7, 112.5, 192.7, 181.7);
        // Landscapes from the bottom of their column, strips in a column beside it.
        let g = geometry(1920.0, 1080.0, &shape(10, 2, 3));
        near(&g.landscapes[0], 1082.2, 299.2, 231.3, 145.4);
        near(&g.landscapes[1], 1082.2, 149.4, 231.3, 145.4);
        near(&g.non_supply[0], 1321.1, 153.0, 155.8, 28.2);
        near(&g.non_supply[2], 1321.1, 228.0, 155.8, 28.2);
        // A lone landscape sits at the top.
        let g = geometry(1920.0, 1080.0, &shape(10, 1, 0));
        near(&g.landscapes[0], 1204.7, 126.7, 266.8, 167.7);
        // Strips with no landscapes go under the kingdom.
        let g = geometry(1920.0, 1080.0, &shape(10, 0, 2));
        near(&g.kingdom[0], 432.8, 280.4, 174.8, 164.8);
        near(&g.non_supply[1], 613.9, 453.0, 176.6, 31.9);
    }

    #[test]
    fn nothing_in_the_kingdom_box_overlaps_or_leaves_it() {
        for (w, h) in [
            (1920.0, 1080.0),
            (1280.0, 720.0),
            (1024.0, 768.0),
            (2560.0, 1080.0),
        ] {
            for (k, l, n) in [
                (10, 0, 0),
                (10, 2, 3),
                (17, 4, 12),
                (8, 1, 0),
                (12, 3, 30),
                (11, 7, 11),
                (10, 5, 9),
            ] {
                let g = geometry(w, h, &shape(k, l, n));
                let all: Vec<&Rect> = g
                    .kingdom
                    .iter()
                    .chain(&g.landscapes)
                    .chain(&g.non_supply)
                    .collect();
                assert_eq!(all.len(), k + l + n);
                let b = g.kingdom_box;
                for (i, a) in all.iter().enumerate() {
                    assert!(
                        a.x >= b.x - 0.5 && a.right() <= b.right() + 0.5,
                        "{w}x{h} {k}/{l}/{n} {a:?} {b:?}"
                    );
                    assert!(
                        a.y >= b.y - 0.5 && a.bottom() <= b.bottom() + 0.5,
                        "{w}x{h} {k}/{l}/{n} {a:?} {b:?}"
                    );
                    for c in &all[i + 1..] {
                        assert!(!overlaps(a, c), "{w}x{h} {k}/{l}/{n} {a:?} {c:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn set_aside_insets_lie_on_their_hosts_right() {
        let pile = Rect::new(100.0, 50.0, 120.0, 113.0);
        let card = inset(pile, false, false, 0, 1);
        assert!(card.x > pile.x + pile.w / 2.0 && card.right() < pile.right());
        assert!(card.bottom() < pile.bottom() && (card.h / card.w - MINI).abs() < 1e-9);
        let boons: Vec<Rect> = (0..3).map(|i| inset(pile, false, true, i, 3)).collect();
        for w in boons.windows(2) {
            assert!(w[1].y >= w[0].bottom() - 0.01 * pile.h, "{boons:?}");
        }
        assert!(boons[0].y >= pile.y + 0.2 * pile.h - 0.01);
        assert!(boons[2].bottom() <= pile.y + 0.8 * pile.h + 0.01);
        let landscape = Rect::new(100.0, 50.0, 120.0, 75.0);
        let card = inset(landscape, true, false, 0, 1);
        assert!(card.y > landscape.y && card.bottom() < landscape.y + 0.8 * landscape.h);
    }

    #[test]
    fn a_lowered_kingdom_ends_above_the_status_bar() {
        for ((w, h), spectator) in [(2000.0, 772.0), (1920.0, 1080.0), (1280.0, 720.0)]
            .into_iter()
            .flat_map(|size| [(size, false), (size, true)])
        {
            let mut s = shape(10, 2, 4);
            s.lowered = true;
            s.spectator = spectator;
            let g = geometry(w, h, &s);
            assert!(g.play_y < g.kingdom_box.y);
            for r in g.kingdom.iter().chain(&g.landscapes).chain(&g.non_supply) {
                assert!(r.bottom() <= g.status.y, "{w}x{h} {r:?} {:?}", g.status);
            }
        }
    }

    #[test]
    fn played_cards_fit_between_the_kingdom_and_the_prompt_in_both_turn_layouts() {
        for (w, h) in [(1280.0, 800.0), (390.0, 844.0), (1920.0, 1080.0)] {
            for spectator in [true, false] {
                for lowered in [true, false] {
                    let mut s = shape(10, 2, 4);
                    s.spectator = spectator;
                    s.lowered = lowered;
                    let g = geometry(w, h, &s);
                    let row = g.play_row(12);
                    for (i, x) in row.xs.iter().enumerate() {
                        let card = Rect::new(*x, g.play_top(i), row.w, row.h);
                        assert!(!overlaps(&card, &g.kingdom_box));
                        assert!(card.bottom() < g.status.y);
                    }
                    assert!(g.status.bottom() < g.hand_y);
                }
            }
        }
    }

    #[test]
    fn portrait_keeps_the_hand_and_phase_controls_clear_of_the_log() {
        for (w, h) in [(320.0, 568.0), (390.0, 844.0), (768.0, 1024.0)] {
            let g = geometry(w, h, &shape(10, 2, 0));
            assert_eq!(g.side.w, w);
            assert!((g.side.bottom() - h).abs() < 0.1);
            assert!(g.hand_y + g.hand_h < g.side.y);
            assert!(g.your_deck.right() <= g.hand_x);
            assert!(g.your_deck.bottom() <= g.side.y);
            // The bars reach as far as the piles between them, and nothing beside them.
            assert!(g.your_bar.w >= 14.0 * g.vw && g.your_bar.right() <= g.hand_x);
            assert_eq!(g.opponent_bars[0].w, g.your_bar.w);
            assert!(g.opponent_bars[0].right() <= g.opp_discard.x.min(g.kingdom_box.x));
            assert!(g.end_button.x - g.status.x >= 30.0 * g.vh);
            assert!(g.status.right() <= w && g.status.bottom() <= g.hand_y);
        }
    }

    #[test]
    fn the_buttons_under_the_options_stay_in_view_however_many_there_are() {
        for (w, h) in [
            (1920.0, 1080.0),
            (1366.0, 768.0),
            (390.0, 844.0),
            (768.0, 1024.0),
        ] {
            let g = geometry(w, h, &shape(10, 2, 0));
            let vh = g.vh;
            let board = Rect::new(0.0, 0.0, 77.0 * g.vw, 100.0 * vh);
            let ability = (21.0 * vh, 8.75 * vh);
            for n in [1, 5, 6, 8, 15, 25] {
                for kept in 1..=3 {
                    let kept = vec![(28.0 * vh, 7.0 * vh); kept];
                    let c = g.side_column(&vec![ability; n], &kept);
                    let at = format!("{w}x{h} {n} options: {c:?}");
                    assert_eq!((c.options.len(), c.kept.len()), (n, kept.len()));
                    for r in &c.kept {
                        assert!(r.x >= 0.0 && r.right() <= board.right(), "{at}");
                        assert!(r.y >= g.side_top && r.bottom() <= board.bottom(), "{at}");
                    }
                    let all: Vec<&Rect> = c.options.iter().chain(&c.kept).collect();
                    let Some(view) = c.scroll else {
                        for w in all.windows(2) {
                            assert!((w[1].y - w[0].bottom() - vh).abs() < 1e-6, "{at}");
                        }
                        assert_eq!(c.options[0].y, g.side_top);
                        continue;
                    };
                    assert!(n > 5 - kept.len(), "{at}");
                    assert!(
                        view.x >= 0.0 && view.right() <= board.right() + 1e-6,
                        "{at}"
                    );
                    assert!(view.bottom() < c.kept[0].y, "{at}");
                    assert!(view.h >= 3.0 * ability.1, "{at}");
                    assert_eq!(c.options[0].y, 0.0);
                    for o in &c.options {
                        assert!(o.x >= 0.0 && o.right() <= view.w - SCROLLBAR + 1e-6, "{at}");
                    }
                    for o in c.options.windows(2) {
                        assert!(o[1].y >= o[0].bottom(), "{at}");
                    }
                    assert!(c.options[n - 1].bottom() > view.h, "{at}");
                }
            }
        }
    }

    #[test]
    fn rows_stay_in_their_range() {
        let g = geometry(1280.0, 720.0, &shape(10, 0, 0));
        for n in [1, 5, 9, 20] {
            let r = g.hand_row(n);
            assert!(r.xs[0] >= g.hand_x - 0.1);
            assert!(r.xs[n - 1] + r.w <= g.hand_right + 0.1);
            let p = g.play_row(n);
            assert!((p.xs[0] - g.play_x).abs() < 0.1);
            assert!(p.xs[n - 1] + p.w <= g.play_right + 0.1 || n == 1);
            for w in p.xs.windows(2) {
                assert!(w[1] - w[0] <= p.w - 2.0 * g.vh + 0.1);
            }
        }
    }

    #[test]
    fn basic_piles_stack_below_the_opponents() {
        let mut s = shape(10, 0, 0);
        for (w, h, victory) in [(1920.0, 1080.0, 5), (3440.0, 1440.0, 4)] {
            s.victory = victory;
            for opponents in 1..=5 {
                s.opponents = opponents;
                let g = geometry(w, h, &s);
                let last_bar = g.opponent_bars.last().unwrap();
                assert!(g.victory[0].y >= last_bar.bottom());
                assert!(g.treasures[0].x >= g.victory[0].right());
                for pile in g.victory.iter().chain(&g.treasures) {
                    assert!(
                        pile.bottom() <= g.your_bar.y,
                        "{w}x{h} {opponents} opponents: {pile:?}"
                    );
                }
                for pile in [g.your_deck, g.your_discard] {
                    assert!(pile.y >= g.your_bar.bottom() && pile.y < h);
                }
            }
        }
    }

    #[test]
    fn hovered_log_card_sits_beside_the_log_column_inside_the_viewport() {
        let g = geometry(1280.0, 800.0, &shape(10, 0, 0));
        // Hovering inside the log column puts the preview to its left, never covering it.
        let r = hover_card_rect((1100.0, 400.0), false, g.side, (1280.0, 800.0));
        assert!(r.right() <= g.side.x - 11.9, "{r:?} side={:?}", g.side);
        assert!(r.x >= 8.0 && r.y >= 8.0 && r.bottom() <= 792.0, "{r:?}");
        // Hovering near the bottom clamps vertically inside the viewport.
        let low = hover_card_rect((1100.0, 780.0), false, g.side, (1280.0, 800.0));
        assert!(low.bottom() <= 792.0 + 1e-6 && low.y >= 8.0, "{low:?}");
        // Landscapes keep their wider aspect ratio and stay beside the log.
        let wide = hover_card_rect((1100.0, 300.0), true, g.side, (1280.0, 800.0));
        assert!(
            wide.w > wide.h && wide.right() <= g.side.x - 11.9,
            "{wide:?}"
        );
        // Hovering outside the side column places the card beside the pointer.
        let table = hover_card_rect((300.0, 300.0), false, g.side, (1280.0, 800.0));
        assert!((table.x - 318.0).abs() < 0.01, "{table:?}");
        // In stacked portrait layout, hovering the bottom log pane puts the preview above it.
        let portrait = geometry(720.0, 1100.0, &shape(10, 0, 0));
        assert_eq!(portrait.side.x, 0.0);
        assert!(portrait.side.y > 0.0);
        let above = hover_card_rect(
            (360.0, portrait.side.y + 80.0),
            false,
            portrait.side,
            (720.0, 1100.0),
        );
        assert!(
            above.bottom() <= portrait.side.y - 11.9 && above.y >= 8.0,
            "{above:?} side={:?}",
            portrait.side
        );
        // Even on a tiny viewport, the preview scales to stay on screen.
        let tiny = hover_card_rect(
            (450.0, 200.0),
            false,
            Rect::new(385.0, 0.0, 115.0, 400.0),
            (500.0, 400.0),
        );
        assert!(
            tiny.x >= 8.0 && tiny.right() <= 492.0 && tiny.y >= 8.0 && tiny.bottom() <= 392.0,
            "{tiny:?}"
        );
    }
}
