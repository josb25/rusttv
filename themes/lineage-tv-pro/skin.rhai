// Lineage TV Pro script (sandboxed Rhai): LineageOS 22 & Android 15 landscape UX.
// State slots:
//   i0 = mode:
//        0 = Home Desktop (cLock + Search + 5x2 Icons + Floating Taskbar)
//        1 = Full-Bleed Trebuchet All Apps Drawer (6x4 grid)
//        2 = Android 15 Split-Pane Quick Settings & Notification Shade
//        3 = Wallpaper & style sheet
//   i1 = focus zone:
//        mode 0 -> 0 = Desktop 5x2 grid (apps 6..16), 1 = Floating Taskbar (slots 0..=6)
//        mode 2 -> 0 = Left QS Shade (tiles + footer), 1 = Right Notification running-app cards
//        mode 3 -> active setting row (0 = Wallpaper, 1 = Monet Color, 2 = Pure Black, 3 = Themed Icons, 4 = TV Settings)
//   i2 = Monet seed preset (0 = Lineage Teal, 1 = Android Blue, 2 = Sage, 3 = Warm Amber, 4 = Lavender)
//   i3 = focused tile index (0..tile_count()-1)
//   i4 = sub-slot / scroll row:
//        mode 0 -> Taskbar slot (0 = All Apps 3x3 button, 1..=6 = Hotseat app 0..5)
//        mode 1 -> Drawer top visible row (6 cols x 4 visible rows)
//        mode 2, zone 0 -> QS active item (0..qcount-1 = RustTV quick-actions, qcount = Pure Black, qcount+1 = Themed Icons, qcount+2 = Wallpaper & style, qcount+3 = TV Settings)
//        mode 2, zone 1 -> focused running app notification index (0..running_count()-1)
//   i5 = Themed Icons toggle (0 = Original Colour, 1 = Material You Themed Icons)
//   i6 = LineageOS Pure Black Dark Theme toggle (0 = Material You Dark, 1 = Pure Black OLED)
//   i7 = Wallpaper choice (0 = Lineage 22 Teal, 1 = Android 15 Blue, 2 = Pure Black)
//   s0 = Monet seed name
//   s1 = Wallpaper name
//   s2 = Focused running app count hint ("2 apps running" or "")

fn monet_name(preset) {
    if preset == 1 { return "Android Blue"; }
    if preset == 2 { return "Sage"; }
    if preset == 3 { return "Warm Amber"; }
    if preset == 4 { return "Lavender"; }
    return "Lineage Teal";
}

fn monet_on_container_hex(preset) {
    if preset == 1 { return "#D3E3FD"; }
    if preset == 2 { return "#D1F7DC"; }
    if preset == 3 { return "#FFEBB8"; }
    if preset == 4 { return "#EDE2FF"; }
    return "#BEF6F8";
}

fn wall_name(wall) {
    if wall == 1 { return "Android 15 Blue"; }
    if wall == 2 { return "Pure Black"; }
    return "Lineage 22 Teal";
}

fn hotseat_len() {
    let n = tile_count();
    if n > 6 { return 6; }
    return n;
}

fn desktop_end() {
    let n = tile_count();
    if n > 16 { return 16; }
    return n;
}

fn running_count() {
    let n = tile_count();
    let count = 0;
    for i in 0..n {
        if tile_running(i) {
            count += 1;
        }
    }
    return count;
}

fn running_tile_index(ordinal) {
    let n = tile_count();
    let seen = 0;
    for i in 0..n {
        if tile_running(i) {
            if seen == ordinal {
                return i;
            }
            seen += 1;
        }
    }
    return -1;
}

fn update_running_hint() {
    let c = running_count();
    if c <= 0 {
        set_str(2, "");
    } else if c == 1 {
        set_str(2, "1 app running");
    } else {
        set_str(2, c + " apps running");
    }
}

fn sync_drawer_scroll(idx) {
    let n = tile_count();
    if n <= 0 {
        set_int(4, 0);
        return;
    }
    let total_rows = (n + 5) / 6;
    let max_row = total_rows - 4;
    if max_row < 0 { max_row = 0; }
    let scroll = get_int(4);
    let row = idx / 6;
    if scroll > max_row { scroll = max_row; }
    if row < scroll {
        scroll = row;
    } else if row >= scroll + 4 {
        scroll = row - 3;
    }
    if scroll < 0 { scroll = 0; }
    set_int(4, scroll);
}

fn apply_themed_icons() {
    if get_int(5) == 0 {
        return;
    }
    let n = tile_count();
    let fg = monet_on_container_hex(get_int(2));
    for i in 0..n {
        let src = tile_image(i);
        if src == 0 {
            continue;
        }
        let styled = img_extract_glyph(src, 0.0, fg);
        if styled == 0 {
            break;
        }
        set_tile_image(i, styled);
    }
}

fn sync_home_zone_from_focus(idx) {
    if get_int(0) != 0 {
        return;
    }
    if idx >= 6 && idx < 16 {
        set_int(1, 0);
    } else if idx < 6 {
        set_int(1, 1);
        set_int(4, idx + 1);
    }
}

fn enter_drawer(target_idx) {
    set_int(0, 1);
    set_int(4, 0);
    if tile_count() > 0 {
        let idx = target_idx;
        if idx < 0 || idx >= tile_count() { idx = 0; }
        focus(idx);
        sync_drawer_scroll(idx);
    }
}

fn exit_drawer() {
    set_int(0, 0);
    let cur = get_int(3);
    if cur >= 6 && cur < 16 {
        set_int(1, 0);
    } else if cur < 6 {
        set_int(1, 1);
        set_int(4, cur + 1);
    } else {
        set_int(1, 1);
        let h = hotseat_len();
        set_int(4, if h > 0 { 1 } else { 0 });
        if h > 0 { focus(0); }
    }
}

fn open_qs_shade() {
    set_int(0, 2);
    set_int(1, 0);
    set_int(4, 0);
}

fn close_qs_shade() {
    set_int(0, 0);
    sync_home_zone_from_focus(get_int(3));
}

fn on_init() {
    let monet = parse_int(load_pref("monet", "0"));
    if monet < 0 || monet > 4 { monet = 0; }
    let themed = parse_int(load_pref("themed_icons", "0"));
    if themed != 1 { themed = 0; }
    let black = parse_int(load_pref("pure_black", "0"));
    if black != 1 { black = 0; }
    let wall = parse_int(load_pref("wallpaper", "0"));
    if wall < 0 || wall > 2 { wall = 0; }

    set_int(0, 0);
    set_int(1, 1);
    set_int(2, monet);
    set_int(3, 0);
    set_int(4, 1);
    set_int(5, themed);
    set_int(6, black);
    set_int(7, wall);

    set_str(0, monet_name(monet));
    set_str(1, wall_name(wall));
    set_str(2, "");
}

fn on_tiles_loaded() {
    apply_themed_icons();
    update_running_hint();
    if get_int(0) == 1 {
        sync_drawer_scroll(get_int(3));
    } else if get_int(0) == 0 {
        if tile_count() == 0 {
            set_int(1, 1);
            set_int(4, 0);
        } else {
            sync_home_zone_from_focus(get_int(3));
        }
    }
}

fn on_focus(index, id, label) {
    set_int(3, index);
    if get_int(0) == 1 {
        sync_drawer_scroll(index);
    } else if get_int(0) == 0 {
        sync_home_zone_from_focus(index);
    }
}

fn set_monet_preset(preset) {
    if preset < 0 || preset > 4 { return; }
    set_int(2, preset);
    set_str(0, monet_name(preset));
    save_pref("monet", "" + preset);
    if get_int(5) == 1 {
        apply_themed_icons();
    }
}

fn set_wallpaper_choice(wall) {
    if wall < 0 || wall > 2 { return; }
    set_int(7, wall);
    set_str(1, wall_name(wall));
    save_pref("wallpaper", "" + wall);
}

fn toggle_pure_black() {
    let next = if get_int(6) == 0 { 1 } else { 0 };
    set_int(6, next);
    save_pref("pure_black", "" + next);
}

fn toggle_themed_icons() {
    let next = if get_int(5) == 0 { 1 } else { 0 };
    set_int(5, next);
    save_pref("themed_icons", "" + next);
    apply_themed_icons();
}

fn trigger_style_row(row_idx, dir) {
    set_int(1, row_idx);
    if row_idx == 0 {
        let next = (get_int(7) + dir + 3) % 3;
        set_wallpaper_choice(next);
    } else if row_idx == 1 {
        let next = (get_int(2) + dir + 5) % 5;
        set_monet_preset(next);
    } else if row_idx == 2 {
        toggle_pure_black();
    } else if row_idx == 3 {
        toggle_themed_icons();
    } else if row_idx == 4 && dir == 1 {
        set_int(0, 0);
        sync_home_zone_from_focus(get_int(3));
        open_settings();
    }
}

fn activate_qs_item(idx) {
    let qcount = quick_action_count();
    let total_tiles = qcount + 2;
    if idx < qcount {
        close_qs_shade();
        quick_click(idx);
    } else if idx == qcount {
        toggle_pure_black();
    } else if idx == qcount + 1 {
        toggle_themed_icons();
    } else if idx == total_tiles {
        set_int(0, 3);
        set_int(1, 0);
    } else if idx == total_tiles + 1 {
        close_qs_shade();
        open_settings();
    }
}

fn move_drawer_down(cur, max_idx) {
    let next = cur + 6;
    if next <= max_idx {
        focus(next);
    } else if (cur / 6) < (max_idx / 6) {
        focus(max_idx);
    }
}

fn find_search_action() {
    let qcount = quick_action_count();
    for i in 0..qcount {
        if quick_action_code(i) == 0 {
            return i;
        }
    }
    return -1;
}

fn on_action(name, arg) {
    if name == "hover_desktop" {
        let i = parse_int(arg);
        if i >= 6 && i < desktop_end() {
            set_int(1, 0);
            if i != get_int(3) { focus(i); }
        }
        return;
    }
    if name == "hover_taskbar" {
        let slot = parse_int(arg);
        let h = hotseat_len();
        if slot >= 0 && slot <= h {
            set_int(1, 1);
            set_int(4, slot);
            if slot >= 1 && (slot - 1) != get_int(3) {
                focus(slot - 1);
            }
        }
        return;
    }
    if name == "hover_drawer" {
        let i = parse_int(arg);
        if i >= 0 && i < tile_count() && i != get_int(3) {
            focus(i);
        }
        return;
    }
    if name == "drawer_open" {
        enter_drawer(0);
        return;
    }
    if name == "drawer_close" {
        exit_drawer();
        return;
    }
    if name == "qs_open" {
        open_qs_shade();
        return;
    }
    if name == "qs_close" {
        close_qs_shade();
        return;
    }
    if name == "qs_hover" {
        let idx = parse_int(arg);
        let max_item = quick_action_count() + 3;
        if idx >= 0 && idx <= max_item {
            set_int(1, 0);
            set_int(4, idx);
        }
        return;
    }
    if name == "qs_click" {
        let idx = parse_int(arg);
        let max_item = quick_action_count() + 3;
        if idx >= 0 && idx <= max_item {
            activate_qs_item(idx);
        }
        return;
    }
    if name == "notif_hover" {
        let ord = parse_int(arg);
        if ord >= 0 && ord < running_count() {
            set_int(1, 1);
            set_int(4, ord);
        }
        return;
    }
    if name == "notif_click" {
        let ord = parse_int(arg);
        let tile_idx = running_tile_index(ord);
        if tile_idx >= 0 {
            close_qs_shade();
            launch(tile_idx);
        }
        return;
    }
    if name == "style_open" {
        set_int(0, 3);
        set_int(1, 0);
        return;
    }
    if name == "style_close" {
        set_int(0, 0);
        sync_home_zone_from_focus(get_int(3));
        return;
    }
    if name == "style_hover" {
        let r = parse_int(arg);
        if r >= 0 && r <= 4 { set_int(1, r); }
        return;
    }
    if name == "style_row" {
        let r = parse_int(arg);
        if r >= 0 && r <= 4 { trigger_style_row(r, 1); }
        return;
    }
    if name == "set_monet" {
        set_int(1, 1);
        set_monet_preset(parse_int(arg));
        return;
    }
    if name == "set_wall" {
        set_int(1, 0);
        set_wallpaper_choice(parse_int(arg));
        return;
    }
    if name == "toggle_black" {
        set_int(1, 2);
        toggle_pure_black();
        return;
    }
    if name == "toggle_themed" {
        set_int(1, 3);
        toggle_themed_icons();
        return;
    }
    if name == "search" {
        let s = find_search_action();
        if s >= 0 {
            set_int(0, 0);
            quick_click(s);
        }
        return;
    }
    if name == "wheel" {
        let mode = get_int(0);
        if mode == 2 || mode == 3 {
            return;
        }
        let max_idx = tile_count() - 1;
        if mode == 0 {
            if arg == "down" {
                enter_drawer(0);
            } else {
                open_qs_shade();
            }
        } else if mode == 1 {
            let cur = get_int(3);
            if arg == "down" {
                move_drawer_down(cur, max_idx);
            } else if cur >= 6 {
                focus(cur - 6);
            } else {
                exit_drawer();
            }
        }
        return;
    }
    if name == "settings" {
        set_int(0, 0);
        sync_home_zone_from_focus(get_int(3));
        open_settings();
    }
}

fn handle_qs_key(key, pressed) {
    if key == "Ok" {
        if !pressed {
            if get_int(1) == 0 {
                activate_qs_item(get_int(4));
            } else {
                let tile_idx = running_tile_index(get_int(4));
                if tile_idx >= 0 {
                    close_qs_shade();
                    launch(tile_idx);
                }
            }
        }
        return true;
    }
    if !pressed {
        return false;
    }
    if key == "Back" || key == "q" {
        close_qs_shade();
        return true;
    }

    let qcount = quick_action_count();
    let total_tiles = qcount + 2;
    let footer_wall = total_tiles;
    let footer_settings = total_tiles + 1;
    let rcount = running_count();

    if get_int(1) == 1 {
        // Right pane: running apps notifications
        let ord = get_int(4);
        if key == "Left" {
            set_int(1, 0);
            set_int(4, if total_tiles >= 2 { 1 } else { 0 });
            return true;
        }
        if key == "Up" {
            if ord > 0 {
                set_int(4, ord - 1);
            } else {
                close_qs_shade();
            }
            return true;
        }
        if key == "Down" {
            if ord + 1 < rcount {
                set_int(4, ord + 1);
            }
            return true;
        }
        return true;
    }

    // Left pane: 2-column QS tiles (0..total_tiles) + footer (footer_wall, footer_settings)
    let idx = get_int(4);
    if idx < 0 || idx > footer_settings { idx = 0; }
    let in_footer = idx >= total_tiles;
    let qcol = if in_footer { idx - total_tiles } else { idx % 2 };

    if key == "Left" {
        if qcol == 1 && idx > 0 {
            set_int(4, idx - 1);
        }
        return true;
    }
    if key == "Right" {
        if in_footer {
            if idx == footer_wall {
                set_int(4, footer_settings);
            } else if rcount > 0 {
                set_int(1, 1);
                set_int(4, 0);
            }
            return true;
        }
        if qcol == 0 && idx + 1 < total_tiles {
            set_int(4, idx + 1);
        } else if rcount > 0 {
            set_int(1, 1);
            set_int(4, 0);
        }
        return true;
    }
    if key == "Up" {
        if in_footer {
            let last_row = (total_tiles - 1) / 2;
            let target = last_row * 2 + qcol;
            if target >= total_tiles { target = total_tiles - 1; }
            set_int(4, target);
            return true;
        }
        if idx >= 2 {
            set_int(4, idx - 2);
            return true;
        }
        close_qs_shade();
        return true;
    }
    if key == "Down" {
        if in_footer {
            return true;
        }
        if idx + 2 < total_tiles {
            set_int(4, idx + 2);
            return true;
        }
        if qcol == 0 {
            set_int(4, footer_wall);
        } else {
            set_int(4, footer_settings);
        }
        return true;
    }
    true
}

fn on_key(key, pressed) {
    let mode = get_int(0);

    if mode == 2 {
        return handle_qs_key(key, pressed);
    }

    // Mode 3: Android 15 / LineageOS "Wallpaper & style" sheet
    if mode == 3 {
        if key == "Ok" {
            if !pressed {
                trigger_style_row(get_int(1), 1);
            }
            return true;
        }
        if !pressed {
            return false;
        }
        let r = get_int(1);
        if key == "Up" {
            set_int(1, if r > 0 { r - 1 } else { 4 });
            return true;
        }
        if key == "Down" {
            set_int(1, (r + 1) % 5);
            return true;
        }
        if key == "Left" {
            if r <= 3 { trigger_style_row(r, -1); }
            return true;
        }
        if key == "Right" {
            if r <= 3 { trigger_style_row(r, 1); }
            return true;
        }
        if key == "Back" || key == "w" {
            set_int(0, 0);
            sync_home_zone_from_focus(get_int(3));
            return true;
        }
        return true;
    }

    // Taskbar slot 0 (All Apps 3x3 dot grid button) consumes both OK press and release.
    if mode == 0 && get_int(1) == 1 && get_int(4) == 0 && key == "Ok" {
        if !pressed {
            enter_drawer(0);
        }
        return true;
    }

    if !pressed {
        return false;
    }

    if key == "q" {
        open_qs_shade();
        return true;
    }
    if key == "w" {
        set_int(0, 3);
        set_int(1, 0);
        return true;
    }
    if key == "a" {
        if mode == 1 { exit_drawer(); } else { enter_drawer(0); }
        return true;
    }
    if key == "/" {
        let s = find_search_action();
        if s >= 0 {
            quick_click(s);
            return true;
        }
    }

    let n = tile_count();
    let max_idx = n - 1;
    let cur = get_int(3);

    if mode == 0 {
        let zone = get_int(1);
        let d_end = desktop_end();
        let h_len = hotseat_len();

        if zone == 0 && d_end > 6 {
            // Desktop 5x2 grid (apps 6..d_end)
            let d_idx = cur - 6;
            if d_idx < 0 || d_idx >= (d_end - 6) { d_idx = 0; }
            let dcol = d_idx % 5;
            let drow = d_idx / 5;
            if key == "Left" {
                if dcol > 0 {
                    focus(cur - 1);
                }
                return true;
            }
            if key == "Right" {
                if dcol < 4 && cur + 1 < d_end {
                    focus(cur + 1);
                }
                return true;
            }
            if key == "Down" {
                if drow == 0 && cur + 5 < d_end {
                    focus(cur + 5);
                } else {
                    set_int(1, 1);
                    let target_slot = dcol + 1;
                    if target_slot > h_len { target_slot = h_len; }
                    set_int(4, target_slot);
                    if target_slot >= 1 {
                        focus(target_slot - 1);
                    }
                }
                return true;
            }
            if key == "Up" {
                if drow == 1 {
                    focus(cur - 5);
                    return true;
                }
                // Up from top desktop row pulls down the 2D Quick Settings Shade cleanly!
                open_qs_shade();
                return true;
            }
            return false;
        }

        // Zone 1: Floating Taskbar (slot 0 = All Apps 3x3, slots 1..=h_len = hotseat apps 0..h_len)
        let slot = get_int(4);
        if slot < 0 || slot > h_len { slot = if h_len > 0 { 1 } else { 0 }; }
        if key == "Left" {
            if slot > 0 {
                let next_slot = slot - 1;
                set_int(4, next_slot);
                if next_slot >= 1 {
                    focus(next_slot - 1);
                }
            }
            return true;
        }
        if key == "Right" {
            if slot < h_len {
                let next_slot = slot + 1;
                set_int(4, next_slot);
                focus(next_slot - 1);
            }
            return true;
        }
        if key == "Up" {
            if d_end > 6 {
                set_int(1, 0);
                let col_guess = if slot >= 1 { slot - 1 } else { 0 };
                if col_guess > 4 { col_guess = 4; }
                let row1_idx = 11 + col_guess;
                let row0_idx = 6 + col_guess;
                let target = if d_end > 11 {
                    if row1_idx < d_end { row1_idx } else { d_end - 1 }
                } else {
                    if row0_idx < d_end { row0_idx } else { d_end - 1 }
                };
                focus(target);
                return true;
            }
            open_qs_shade();
            return true;
        }
        if key == "Down" {
            enter_drawer(0);
            return true;
        }
        return false;
    }

    // Mode 1: Full-Bleed Trebuchet All Apps Drawer (6 columns)
    if max_idx < 0 {
        if key == "Back" {
            exit_drawer();
            return true;
        }
        return false;
    }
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
        move_drawer_down(cur, max_idx);
        return true;
    }
    if key == "Up" {
        if cur >= 6 {
            focus(cur - 6);
            return true;
        }
        exit_drawer();
        return true;
    }
    if key == "Back" {
        exit_drawer();
        return true;
    }

    false
}
