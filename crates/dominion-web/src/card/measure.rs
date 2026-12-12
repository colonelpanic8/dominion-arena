//! Text widths for fitting: measured with a canvas in the browser, in the same fonts the
//! card is drawn with (whichever of them have loaded); estimated natively.

use super::fit::{Approx, Font, Measure};

/// The font stacks of cards.css, at 100px.
#[cfg_attr(not(all(feature = "web", target_arch = "wasm32")), allow(dead_code))]
pub fn canvas_font(font: Font) -> &'static str {
    match font {
        Font::Body => "100px DomBody, 'Times New Roman', 'Liberation Serif', serif",
        Font::BodyBold => "bold 100px DomBody, 'Times New Roman', 'Liberation Serif', serif",
        Font::BodyItalic => "italic 100px DomBody, 'Times New Roman', 'Liberation Serif', serif",
        Font::Number => "bold 100px DomNum, 'Times New Roman', 'Liberation Serif', serif",
        Font::Title => "100px DomTitle, 'Times New Roman', 'Liberation Serif', serif",
    }
}

/// The measurer for the current fonts; `generation` changes when fonts load.
pub fn measurer(generation: u32) -> Box<dyn Measure> {
    imp::measurer(generation)
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
mod imp {
    use super::{Approx, Font, Measure, canvas_font};
    use std::cell::RefCell;
    use std::collections::HashMap;
    use wasm_bindgen::JsCast;
    use web_sys::CanvasRenderingContext2d;

    /// Widths by font and text, for one font generation.
    type Widths = (u32, [HashMap<String, f32>; 5]);

    thread_local! {
        static CTX: RefCell<Option<(CanvasRenderingContext2d, Option<Font>)>> =
            const { RefCell::new(None) };
        static CACHE: RefCell<Widths> = RefCell::new((0, std::array::from_fn(|_| HashMap::new())));
    }

    fn font_index(font: Font) -> usize {
        match font {
            Font::Body => 0,
            Font::BodyBold => 1,
            Font::BodyItalic => 2,
            Font::Number => 3,
            Font::Title => 4,
        }
    }

    fn ensure_context() -> bool {
        CTX.with(|c| {
            if c.borrow().is_none() {
                let Some(ctx) = web_sys::window()
                    .and_then(|w| w.document())
                    .and_then(|d| d.create_element("canvas").ok())
                    .and_then(|e| e.dyn_into::<web_sys::HtmlCanvasElement>().ok())
                    .and_then(|c| c.get_context("2d").ok().flatten())
                    .and_then(|ctx| ctx.dyn_into::<CanvasRenderingContext2d>().ok())
                else {
                    return false;
                };
                *c.borrow_mut() = Some((ctx, None));
            }
            true
        })
    }

    struct Canvas {
        generation: u32,
    }

    impl Measure for Canvas {
        fn width(&self, text: &str, font: Font) -> f32 {
            CACHE.with(|cache| {
                let mut cache = cache.borrow_mut();
                if cache.0 != self.generation {
                    *cache = (self.generation, std::array::from_fn(|_| HashMap::new()));
                }
                let bucket = &mut cache.1[font_index(font)];
                if let Some(&w) = bucket.get(text) {
                    return w;
                }
                let w = CTX.with(|c| {
                    let mut borrow = c.borrow_mut();
                    let Some((ctx, current)) = borrow.as_mut() else {
                        return Approx.width(text, font);
                    };
                    if *current != Some(font) {
                        ctx.set_font(canvas_font(font));
                        *current = Some(font);
                    }
                    ctx.measure_text(text)
                        .map(|m| m.width() as f32 / 100.0)
                        .unwrap_or_else(|_| Approx.width(text, font))
                });
                bucket.insert(text.to_string(), w);
                w
            })
        }
    }

    pub fn measurer(generation: u32) -> Box<dyn Measure> {
        if ensure_context() {
            Box::new(Canvas { generation })
        } else {
            Box::new(Approx)
        }
    }
}

#[cfg(not(all(feature = "web", target_arch = "wasm32")))]
mod imp {
    use super::{Approx, Measure};

    pub fn measurer(_generation: u32) -> Box<dyn Measure> {
        Box::new(Approx)
    }
}
