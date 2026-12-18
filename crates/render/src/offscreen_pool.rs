//! Offscreen canvases kept for the next layer and the next frame.
//!
//! A see-through or blended layer that the CPU composites draws onto a full-view
//! transparent canvas of its own (`render_frame`). Every such layer and every frame used to
//! allocate that canvas with `Canvas::new(w, h)` and free it after compositing, which at 4K is
//! a 33 MB allocation per offscreen layer per frame. Keeping one canvas per thread and view size
//! and clearing it before reuse removes the repeated allocation while preserving the exact
//! pixels a fresh transparent canvas draws.
//!
//! The pool holds at most one canvas: an offscreen layer is composited before the next one is
//! drawn, so one buffer is reused within the frame and across frames. A canvas of another size
//! (a resized window) replaces the old one; the memory kept is at most one full-view RGBA
//! buffer of the current view.

use std::cell::RefCell;

use tiny_skia::{Pixmap, PremultipliedColorU8};

use crate::Canvas;

thread_local! {
    static POOL: RefCell<Option<(u32, u32, Pixmap)>> = const { RefCell::new(None) };
}

/// A transparent canvas `width` x `height` pixels: the pooled one of that size when there is
/// one, cleared to transparent, else a newly allocated one. `None` when tiny-skia can't hold
/// the size.
pub(crate) fn canvas(width: u32, height: u32) -> Option<Canvas> {
    let recycled = POOL.with(|pool| {
        let mut slot = pool.borrow_mut();
        if matches!(&*slot, Some((w, h, _)) if *w == width && *h == height) {
            slot.take().map(|(_, _, pm)| pm)
        } else {
            None
        }
    });
    let pm = match recycled {
        Some(mut pm) => {
            pm.pixels_mut().fill(PremultipliedColorU8::TRANSPARENT);
            pm
        }
        None => Pixmap::new(width, height)?,
    };
    Some(Canvas::from_pixmap(pm))
}

/// Takes a composited offscreen canvas back for the next one of its size, leaving `canvas` a
/// 1 × 1 empty canvas for its caller's drop. Only a plain canvas that draws pixels is pooled: a
/// recording canvas keeps vectors instead, and a padded canvas holds a layer's drop-shadow pad
/// and is not map-sized (`Canvas::padded`), so neither is ever pooled. A canvas whose pixels were
/// moved into a kept picture is no longer passed in.
pub(crate) fn recycle(canvas: &mut Canvas) {
    if canvas.is_recording() || !canvas.pad().is_none() {
        return;
    }
    let Some(empty) = Canvas::new(1, 1) else {
        return;
    };
    let old = std::mem::replace(canvas, empty);
    let pm = old.into_pixmap();
    POOL.with(|pool| {
        *pool.borrow_mut() = Some((pm.width(), pm.height(), pm));
    });
}
