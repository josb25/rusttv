// Lineage TV Pro script (sandboxed Rhai).
// State slots:
//   i0 = mode: 0 = Trebuchet Home + Hotseat Dock, 1 = All Apps Drawer, 2 = Quick Settings Shade
//   i1 = Quick Settings focused tile (0..=5)
//   i2 = Monet accent preset (0 = Lineage Teal, 1 = Cyanogen Blue, 2 = Mint, 3 = Amber, 4 = Orchid)
//   i3 = focused app index (0..tile_count()-1)
//   i4 = scroll offset (first dock slot in mode 0 [6 visible], top visible row in mode 1 [6x3])
//   i5 = icon style (0 = Original Colour, 1 = Monet Tinted, 2 = Monochrome Glyph)
//   i6 = icon shape (0 = Squircle, 1 = Circle, 2 = TV Card 16:9)
//   i7 = start view preference (0 = Home + Dock, 1 = All Apps)
//   s0 = accent preset name
//   s1 = icon style name
//   s2 = icon shape name
//   s3 = focused app counter ("1 / 12")
//   s4 = start view label ("Home + Dock" / "All Apps")
//   s5 = total apps pill ("12 apps")

fn accent_name(preset) {
    if preset == 1 { return "Cyanogen Blue"; }
    if preset == 2 { return "Mint"; }
    if preset == 3 { return "Amber"; }
    if preset == 4 { return "Orchid"; }
    return "Lineage Teal";
}

fn accent_fg_hex(preset) {
    if preset == 1 { return "#6CC4FF"; }
    if preset == 2 { return "#6DD58C"; }
    if preset == 3 { return "#F5BF42"; }
    if preset == 4 { return "#CFBCFF"; }
    return "#4FD8DC";
}

fn style_name(style) {
    if style == 1 { return "Monet Tinted"; }
    if style == 2 { return "Monochrome"; }
    return "Original";
}

fn shape_name(shape) {
    if shape == 1 { return "Circle"; }
    if shape == 2 { return "TV Card"; }
    return "Squircle";
}

fn start_name(start_view) {
    if start_view == 1 { return "All Apps"; }
    return "Home + Dock";
}

fn update_counters(index) {
    let n = tile_count();
    set_str(5, n + " apps");
    if n <= 0 {
        set_str(3, "0 / 0");
    } else {
        let clamped = index;
        if clamped < 0 { clamped = 0; }
        if clamped >= n { clamped = n - 1; }
        set_str(3, (clamped + 1) + " / " + n);
    }
}

fn sync_scroll(idx, mode) {
    let n = tile_count();
    if n <= 0 {
        set_int(4, 0);
        return;
    }
    let scroll = get_int(4);
    if mode == 0 {
        // Hotseat dock shows 6 slots at once.
        let max_scroll = n - 6;
        if max_scroll < 0 { max_scroll = 0; }
        if scroll > max_scroll { scroll = max_scroll; }
        if idx < scroll {
            scroll = idx;
        } else if idx >= scroll + 6 {
            scroll = idx - 5;
        }
        if scroll < 0 { scroll = 0; }
        set_int(4, scroll);
    } else if mode == 1 {
        // All Apps drawer: 6 columns x 3 visible rows.
        let total_rows = (n + 5) / 6;
        let max_row = total_rows - 3;
        if max_row < 0 { max_row = 0; }
        let row = idx / 6;
        if scroll > max_row { scroll = max_row; }
        if row < scroll {
            scroll = row;
        } else if row >= scroll + 3 {
            scroll = row - 2;
        }
        if scroll < 0 { scroll = 0; }
        set_int(4, scroll);
    }
}

fn apply_icon_style() {
    let n = tile_count();
    update_counters(get_int(3));
    let style = get_int(5);
    if style == 0 {
        // Original artwork uses skin tile `image` directly without allocating handles.
        return;
    }
    let fg = if style == 1 { accent_fg_hex(get_int(2)) } else { "#E4F1F2" };
    let alpha = if style == 1 { 0.24 } else { 0.20 };
    for i in 0..n {
        let src = tile_image(i);
        if src == 0 {
            continue;
        }
        let styled = img_extract_glyph(src, alpha, fg);
        if styled == 0 {
            break;
        }
        set_tile_image(i, styled);
    }
}

fn on_init() {
    let accent = parse_int(load_pref("accent", "0"));
    if accent < 0 || accent > 4 { accent = 0; }
    let style = parse_int(load_pref("icon_style", "0"));
    if style < 0 || style > 2 { style = 0; }
    let shape = parse_int(load_pref("icon_shape", "0"));
    if shape < 0 || shape > 2 { shape = 0; }
    let start_view = parse_int(load_pref("start_view", "0"));
    if start_view != 1 { start_view = 0; }

    set_int(0, start_view);
    set_int(1, 0);
    set_int(2, accent);
    set_int(3, 0);
    set_int(4, 0);
    set_int(5, style);
    set_int(6, shape);
    set_int(7, start_view);

    set_str(0, accent_name(accent));
    set_str(1, style_name(style));
    set_str(2, shape_name(shape));
    set_str(3, "0 / 0");
    set_str(4, start_name(start_view));
    set_str(5, "0 apps");
}

fn on_tiles_loaded() {
    apply_icon_style();
    sync_scroll(get_int(3), get_int(0));
}

fn on_focus(index, id, label) {
    set_int(3, index);
    update_counters(index);
    sync_scroll(index, get_int(0));
}

fn open_mode(next_mode) {
    set_int(0, next_mode);
    if next_mode == 0 || next_mode == 1 {
        set_int(4, 0);
        sync_scroll(get_int(3), next_mode);
    }
}

fn trigger_qs_tile(qs_idx) {
    set_int(1, qs_idx);
    if qs_idx == 0 {
        let next = (get_int(2) + 1) % 5;
        set_int(2, next);
        set_str(0, accent_name(next));
        save_pref("accent", "" + next);
        if get_int(5) == 1 {
            apply_icon_style();
        }
    } else if qs_idx == 1 {
        let next = (get_int(5) + 1) % 3;
        set_int(5, next);
        set_str(1, style_name(next));
        save_pref("icon_style", "" + next);
        apply_icon_style();
    } else if qs_idx == 2 {
        let next = (get_int(6) + 1) % 3;
        set_int(6, next);
        set_str(2, shape_name(next));
        save_pref("icon_shape", "" + next);
    } else if qs_idx == 3 {
        let next = if get_int(7) == 0 { 1 } else { 0 };
        set_int(7, next);
        set_str(4, start_name(next));
        save_pref("start_view", "" + next);
    } else if qs_idx == 4 {
        open_mode(1);
    } else if qs_idx == 5 {
        open_mode(0);
        open_settings();
    }
}

fn move_grid_down(cur, max_idx) {
    let next = cur + 6;
    if next <= max_idx {
        focus(next);
    } else if (cur / 6) < (max_idx / 6) {
        focus(max_idx);
    }
}

fn on_action(name, arg) {
    if name == "hover" {
        let i = parse_int(arg);
        if i >= 0 && i < tile_count() && i != get_int(3) {
            focus(i);
        }
    } else if name == "drawer_open" {
        open_mode(1);
    } else if name == "drawer_close" {
        open_mode(0);
    } else if name == "drawer_toggle" {
        open_mode(if get_int(0) == 1 { 0 } else { 1 });
    } else if name == "qs_open" {
        set_int(0, 2);
    } else if name == "qs_close" {
        open_mode(get_int(7));
    } else if name == "qs_toggle" {
        if get_int(0) == 2 {
            open_mode(get_int(7));
        } else {
            set_int(0, 2);
        }
    } else if name == "qs_click" {
        let idx = parse_int(arg);
        if idx >= 0 && idx <= 5 {
            trigger_qs_tile(idx);
        }
    } else if name == "qs_hover" {
        let idx = parse_int(arg);
        if idx >= 0 && idx <= 5 {
            set_int(1, idx);
        }
    } else if name == "wheel" {
        let mode = get_int(0);
        if mode == 2 {
            return;
        }
        let cur = get_int(3);
        let max_idx = tile_count() - 1;
        if mode == 0 {
            if arg == "down" {
                open_mode(1);
            } else if cur > 0 {
                focus(cur - 1);
            }
        } else if mode == 1 {
            if arg == "down" {
                move_grid_down(cur, max_idx);
            } else if cur >= 6 {
                focus(cur - 6);
            } else {
                open_mode(0);
            }
        }
    } else if name == "settings" {
        open_settings();
    }
}

fn on_key(key, pressed) {
    let mode = get_int(0);

    // Quick Settings shade captures all D-pad / OK keys cleanly.
    if mode == 2 {
        if key == "Ok" {
            if pressed {
                trigger_qs_tile(get_int(1));
            }
            return true;
        }
        if !pressed {
            return false;
        }
        let q = get_int(1);
        let qcol = q % 3;
        let qrow = q / 3;
        if key == "Left" {
            set_int(1, if qcol > 0 { q - 1 } else { q + 2 });
            return true;
        }
        if key == "Right" {
            set_int(1, if qcol < 2 { q + 1 } else { q - 2 });
            return true;
        }
        if key == "Up" || key == "Down" {
            let next_row = if qrow == 0 { 1 } else { 0 };
            set_int(1, next_row * 3 + qcol);
            return true;
        }
        if key == "Back" || key == "q" {
            open_mode(get_int(7));
            return true;
        }
        return true;
    }

    if !pressed {
        return false;
    }

    if key == "q" {
        set_int(0, 2);
        return true;
    }
    if key == "t" {
        trigger_qs_tile(0);
        return true;
    }
    if key == "a" {
        open_mode(if mode == 1 { 0 } else { 1 });
        return true;
    }

    let cur = get_int(3);
    let max_idx = tile_count() - 1;
    if max_idx < 0 {
        return false;
    }

    if mode == 0 {
        // Trebuchet Home Desktop + Hotseat Dock.
        if key == "Left" {
            if cur > 0 { focus(cur - 1); }
            return true;
        }
        if key == "Right" {
            if cur < max_idx { focus(cur + 1); }
            return true;
        }
        if key == "Down" {
            open_mode(1);
            return true;
        }
        if key == "Up" {
            // Fall through so RustTV moves focus to its top-right menu.
            return false;
        }
        return false;
    }

    // All Apps Drawer: 6-column Trebuchet grid.
    let gcol = cur % 6;
    if key == "Left" {
        if gcol > 0 {
            focus(cur - 1);
        }
        return true;
    }
    if key == "Right" {
        if gcol + 1 < 6 && cur < max_idx {
            focus(cur + 1);
        }
        return true;
    }
    if key == "Down" {
        move_grid_down(cur, max_idx);
        return true;
    }
    if key == "Up" {
        if cur >= 6 {
            focus(cur - 6);
            return true;
        }
        open_mode(0);
        return true;
    }
    if key == "Back" {
        open_mode(0);
        return true;
    }

    false
}
