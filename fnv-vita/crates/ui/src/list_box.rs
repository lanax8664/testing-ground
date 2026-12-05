//! The original ListBox scrolling, as pure functions (c-298).
//!
//! Sources (confirmed): nv-rs listbox.rs `ListBox::SetTotalListHeight` (0071ad30) and
//! startmenu.rs `ListBox::ScrollToHighlight` (007a5e70); `004e4430` = ceilf
//! (nv-rs teswater.rs); menus\prefabs\list_box_template.xml rows
//! `y = _y - lb_scrollbar._current_value * parent._scroll_delta`;
//! scrollbar_vert.xml clamps `_current_value` to `[0, _number_of_items - _number_of_visible_items]`.
//! The scrollbar value is a step index, not pixels; one step = `_scroll_delta` pixels.

/// What `SetTotalListHeight` writes: scrollbar `_number_of_items` = `steps`, and the
/// container's `_scroll_delta` = `delta` only when `steps > 1` (else the XML value stays).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ListHeight {
    pub steps: i32,
    pub delta: Option<f32>,
}

/// 0071ad30: `total` = fTotalListHeight, `height` = container height, `count` = unfiltered items.
pub fn set_total_list_height(total: f32, height: f32, count: u32) -> ListHeight {
    let mut steps = 1i32;
    if total > 0.0 && height > 0.0 {
        if height < total {
            let share = (f64::from(count) * f64::from(total - height) / f64::from(total)) as f32;
            let whole = (f64::from(share).ceil() as f32) as i32; // ceilf then _ftol2_sse
            steps = whole.wrapping_add(1).max(2);
        }
        if steps > 1 {
            let delta = (f64::from(total - height) / f64::from(steps - 1)) as f32;
            return ListHeight { steps, delta: Some(delta) };
        }
    }
    ListHeight { steps, delta: None }
}

/// The scrollbar's `_current_value` clamp from scrollbar_vert.xml.
pub fn clamp_value(value: f32, number_of_items: f32, number_of_visible_items: f32) -> f32 {
    value.min(number_of_items - number_of_visible_items).max(0.0)
}

/// 007a5e70: step the scrollbar value by ±1 until the highlighted row (`row_y` = its `_y`,
/// `row_height`) lies inside the container (`container_height`), or the value stops changing.
/// `max_value` = `_number_of_items - _number_of_visible_items`. Returns the new value and
/// whether `_SetInCode` was poked (the row was outside at the start).
pub fn scroll_to_highlight(
    value: f32,
    row_y: f32,
    row_height: f32,
    container_height: f32,
    delta: f32,
    max_value: f32,
) -> (f32, bool) {
    if !(container_height > 0.0) {
        return (value, false);
    }
    let outside = |value: f32| {
        let y = row_y - value * delta;
        let above = f64::from(y) < 0.0;
        let below = f64::from(container_height) < f64::from(row_height) + f64::from(y);
        (above, below)
    };
    let (mut above, mut below) = outside(value);
    let was_outside = above || below;
    let mut value = value;
    while above || below {
        let step = if above { -1.0 } else { 1.0 };
        let moved = clamp_value((f64::from(step) + f64::from(value)) as f32, max_value, 0.0);
        if moved == value {
            break; // the exe logs "scrollbar loop" and stops
        }
        value = moved;
        (above, below) = outside(value);
    }
    (value, was_outside)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn total_list_height_matches_nv_rs_case() {
        // nv-rs total_list_height_sets_the_scroll_steps: 10 items, total 300, height 100.
        let result = set_total_list_height(300.0, 100.0, 10);
        assert_eq!(result.steps, 8);
        assert_eq!(result.delta, Some((200.0f64 / 7.0) as f32));
        // No overflow: one step, delta untouched.
        assert_eq!(set_total_list_height(300.0, 400.0, 10), ListHeight { steps: 1, delta: None });
    }

    #[test]
    fn scroll_steps_until_the_row_fits() {
        let h = set_total_list_height(240.0, 100.0, 12); // 12 rows of 20 px
        let delta = h.delta.unwrap();
        let max = (h.steps - 1) as f32;
        // Last row (y 220) from the top: scrolls down until fully visible.
        let (value, poked) = scroll_to_highlight(0.0, 220.0, 20.0, 100.0, delta, max);
        assert!(poked);
        let y = 220.0 - value * delta;
        assert!(y >= 0.0 && y + 20.0 <= 100.0);
        // Already visible: unchanged, no poke.
        assert_eq!(scroll_to_highlight(0.0, 20.0, 20.0, 100.0, delta, max), (0.0, false));
        // Back to the first row.
        assert_eq!(scroll_to_highlight(value, 0.0, 20.0, 100.0, delta, max).0, 0.0);
    }
}
