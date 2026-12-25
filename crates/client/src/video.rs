//! The window's video mode from `r_mode`, `r_fullscreen` and the custom
//! size, and the pick of a monitor mode for exclusive fullscreen
//! (docs/research/cod11-front-end.md 21).

/// CoDMP.exe's mode table (0x5716c0, 13 rows of name, width, height and
/// pixel aspect 1.0, read by `R_GetModeInfo` 0x4b0ec0).
pub const MODES: [(u32, u32); 13] = [
    (320, 240),
    (400, 300),
    (512, 384),
    (640, 480),
    (800, 600),
    (960, 720),
    (1024, 768),
    (1152, 864),
    (1280, 1024),
    (1600, 1200),
    (2048, 1536),
    (856, 480),
    (1920, 1200),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fullscreen {
    Windowed,
    /// `r_fullscreen 1`: a borderless window over the whole monitor at the
    /// desktop's own resolution.
    Borderless,
    /// `r_fullscreen 2`: the monitor switched to the mode closest to the
    /// asked size.
    Exclusive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoMode {
    /// The size `r_mode` asks for; `None` keeps the window's own.
    pub size: Option<(u32, u32)>,
    pub fullscreen: Fullscreen,
    /// The refresh rate exclusive fullscreen asks for (CoD2's and CoD4's
    /// `r_displayRefresh`, `%i Hz`); `None` takes the highest.
    pub refresh_hz: Option<u32>,
}

/// `r_mode` -1 is the custom size when both its sides are set (vcod registers
/// them 0), and any other mode past the table keeps the window's size. CoD2's
/// `r_mode` is the mode's name, `WxH` ([`cod2_mode_lists`]).
pub fn video_mode(r_mode: &str, r_fullscreen: i32, custom: (i32, i32)) -> VideoMode {
    let named = parse_size(r_mode);
    let index = vcod_common::text::cvar_float(r_mode) as i32;
    let size = match (named, index) {
        (Some(size), _) => Some(size),
        (None, -1) if custom.0 > 0 && custom.1 > 0 => Some((custom.0 as u32, custom.1 as u32)),
        (None, m) => usize::try_from(m).ok().and_then(|m| MODES.get(m).copied()),
    };
    let fullscreen = match r_fullscreen {
        0 => Fullscreen::Windowed,
        2 => Fullscreen::Exclusive,
        _ => Fullscreen::Borderless,
    };
    VideoMode {
        size,
        fullscreen,
        refresh_hz: None,
    }
}

/// `WxH` as a size, both sides parsed as integers.
pub fn parse_size(s: &str) -> Option<(u32, u32)> {
    let (w, h) = s.split_once('x')?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
}

/// A rectangle in the desktop's pixels: its corner and its size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub at: (i32, i32),
    pub size: (u32, u32),
}

/// `vc_window`, `WxH+X+Y`: the window's inner size and its frame's corner.
/// Wayland names no corner, so there it is `WxH`, in logical pixels, which
/// winit makes a Wayland window in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowPlace {
    pub size: (u32, u32),
    pub at: Option<(i32, i32)>,
}

impl std::fmt::Display for WindowPlace {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}x{}", self.size.0, self.size.1)?;
        match self.at {
            Some((x, y)) => write!(f, "+{x}+{y}"),
            None => Ok(()),
        }
    }
}

/// `None` also for a size no player can use: a side under the smallest of
/// [`MODES`] or over the largest texture.
pub fn parse_place(s: &str) -> Option<WindowPlace> {
    let mut parts = s.split('+');
    let size = parse_size(parts.next()?)?;
    let at = match (parts.next(), parts.next(), parts.next()) {
        (None, ..) => None,
        (Some(x), Some(y), None) => Some((x.trim().parse().ok()?, y.trim().parse().ok()?)),
        _ => return None,
    };
    let usable = (320..=16384).contains(&size.0) && (240..=16384).contains(&size.1);
    usable.then_some(WindowPlace { size, at })
}

/// `place` on today's `monitors`, and the monitor it is on. The size is at
/// most the monitor's. A window whose title or middle is off that monitor
/// slides onto it, and one that touches none loses its corner.
pub fn fit_place(place: WindowPlace, monitors: &[Rect]) -> (WindowPlace, Option<usize>) {
    let spans = |r: &Rect| {
        let span = |at: i32, len: u32| (i64::from(at), i64::from(at) + i64::from(len));
        [span(r.at.0, r.size.0), span(r.at.1, r.size.1)]
    };
    let on = place.at.and_then(|at| {
        let window = spans(&Rect {
            at,
            size: place.size,
        });
        let overlap = |m: &Rect| -> i64 {
            let shared = |(a, b): ((i64, i64), (i64, i64))| (a.1.min(b.1) - a.0.max(b.0)).max(0);
            window.into_iter().zip(spans(m)).map(shared).product()
        };
        let i = (0..monitors.len()).max_by_key(|&i| overlap(&monitors[i]))?;
        (overlap(&monitors[i]) > 0).then_some((at, i))
    });
    let Some((at, i)) = on else {
        // A Wayland output without a current mode is 0x0.
        let most = |side: fn(&Rect) -> u32| {
            let sides = monitors.iter().map(side).filter(|&s| s > 0);
            sides.max().unwrap_or(u32::MAX)
        };
        let size = (
            place.size.0.min(most(|m| m.size.0)),
            place.size.1.min(most(|m| m.size.1)),
        );
        return (WindowPlace { size, at: None }, None);
    };
    let m = &monitors[i];
    let size = (place.size.0.min(m.size.0), place.size.1.min(m.size.1));
    let ([across, down], [mx, my]) = (spans(&Rect { at, size }), spans(m));
    let holds = |span: (i64, i64), v: i64| (span.0..span.1).contains(&v);
    let middle = |span: (i64, i64)| (span.0 + span.1) / 2;
    let shown = holds(mx, middle(across)) && holds(my, down.0) && holds(my, middle(down));
    let slide =
        |at: i32, len: u32, m: (i64, i64)| i64::from(at).clamp(m.0, m.1 - i64::from(len)) as i32;
    let at = match shown {
        true => at,
        false => (slide(at.0, size.0, mx), slide(at.1, size.1, my)),
    };
    (WindowPlace { size, at: Some(at) }, Some(i))
}

/// The first start's window, in logical pixels: 1600x900, or 90% of a
/// smaller `monitor`. A session that knows no monitor names one of 0 or 1 px.
pub fn default_size(monitor: (f64, f64)) -> (f64, f64) {
    let side = |want: f64, of: f64| if of > 1.0 { want.min(of * 0.9) } else { want };
    (side(1600.0, monitor.0), side(900.0, monitor.1))
}

/// The sizes [`cod2_mode_lists`] lists under a display that reports only
/// its own: the usual 4:3, 16:10 and 16:9 desktop modes.
const STANDARD_SIZES: [(u32, u32); 18] = [
    (640, 480),
    (800, 600),
    (1024, 768),
    (1152, 864),
    (1280, 720),
    (1280, 800),
    (1280, 960),
    (1280, 1024),
    (1366, 768),
    (1440, 900),
    (1600, 900),
    (1600, 1200),
    (1680, 1050),
    (1920, 1080),
    (1920, 1200),
    (2560, 1080),
    (2560, 1440),
    (2560, 1600),
];

/// One of a monitor's video modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonitorMode {
    pub size: (u32, u32),
    pub refresh_mhz: u32,
    pub bit_depth: u16,
}

/// CoD2's `r_mode` and `r_displayRefresh` domains (`R_BeginRegistration`, Mac
/// 0xcb5f6): each size of at least 640 x 480 once, as `%ix%i`, and each refresh
/// rate once, as `%i Hz`, in size order.
pub fn cod2_mode_lists(modes: &[MonitorMode]) -> (Vec<String>, Vec<String>) {
    let hz = |m: &MonitorMode| (m.refresh_mhz + 500) / 1000;
    let mut sorted: Vec<(u32, u32, u32)> =
        modes.iter().map(|m| (m.size.0, m.size.1, hz(m))).collect();
    sorted.sort_unstable();
    let mut sizes: Vec<(u32, u32)> = Vec::new();
    let mut rates: Vec<u32> = Vec::new();
    for &(w, h, r) in &sorted {
        if w >= 640 && h >= 480 && sizes.last() != Some(&(w, h)) {
            sizes.push((w, h));
        }
        if !rates.contains(&r) {
            rates.push(r);
        }
    }
    // A Wayland output names only the mode in use, where retail's adapter
    // lists every mode it drives: the common sizes that fit it stand in.
    if let [native] = sizes[..] {
        sizes = STANDARD_SIZES
            .iter()
            .copied()
            .filter(|&(w, h)| w <= native.0 && h <= native.1 && (w, h) != native)
            .chain([native])
            .collect();
        sizes.sort_unstable();
    }
    (
        sizes.iter().map(|(w, h)| format!("{w}x{h}")).collect(),
        rates.iter().map(|r| format!("{r} Hz")).collect(),
    )
}

/// The mode closest to `want`: the same size, else the least difference in
/// area, then in aspect; among equals the refresh rate nearest `hz`, else the
/// highest, then the deepest colour.
pub fn closest_mode_at(want: (u32, u32), hz: Option<u32>, modes: &[MonitorMode]) -> Option<usize> {
    let off_hz = |m: &MonitorMode| {
        hz.map_or(0, |hz| {
            (i64::from(m.refresh_mhz) - i64::from(hz) * 1000).abs()
        })
    };
    let area = |(w, h): (u32, u32)| i64::from(w) * i64::from(h);
    let aspect = |(w, h): (u32, u32)| w as f32 / h.max(1) as f32;
    let key = |m: &MonitorMode| {
        (
            (area(m.size) - area(want)).abs(),
            ((aspect(m.size) - aspect(want)).abs() * 1000.0) as i64,
            off_hz(m),
            std::cmp::Reverse(m.refresh_mhz),
            std::cmp::Reverse(m.bit_depth),
        )
    };
    (0..modes.len()).min_by_key(|&i| key(&modes[i]))
}

/// Alt+Enter (CoDMP.exe 0x466e52): the `r_fullscreen` it sets before it queues
/// `vid_restart`. Retail skips it while a map loads (`cls.state` 4).
pub fn toggled(r_fullscreen: i32) -> i32 {
    i32::from(r_fullscreen == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_mode_reads_the_table_and_minus_one_the_custom_size() {
        assert_eq!(video_mode("3", 0, (0, 0)).size, Some((640, 480)));
        assert_eq!(video_mode("12", 0, (0, 0)).size, Some((1920, 1200)));
        assert_eq!(video_mode("13", 0, (0, 0)).size, None);
        assert_eq!(video_mode("-1", 0, (0, 0)).size, None, "the window's own");
        assert_eq!(video_mode("-1", 0, (3440, 1440)).size, Some((3440, 1440)));
        assert_eq!(video_mode("-1", 0, (2560, 0)).size, None);
        assert_eq!(video_mode("-2", 0, (2560, 1080)).size, None);
    }

    #[test]
    fn r_fullscreen_picks_windowed_borderless_or_exclusive() {
        let full = |v| video_mode("-1", v, (0, 0)).fullscreen;
        assert_eq!(full(0), Fullscreen::Windowed);
        assert_eq!(full(1), Fullscreen::Borderless);
        assert_eq!(full(2), Fullscreen::Exclusive);
        assert_eq!(full(3), Fullscreen::Borderless);
    }

    #[test]
    fn exclusive_takes_the_exact_size_at_its_best_rate_else_the_nearest() {
        let m = |w, h, hz: u32, bits| MonitorMode {
            size: (w, h),
            refresh_mhz: hz * 1000,
            bit_depth: bits,
        };
        let modes = [
            m(1920, 1080, 60, 32),
            m(2560, 1440, 60, 32),
            m(2560, 1440, 144, 32),
            m(2560, 1440, 144, 24),
            m(1280, 720, 60, 32),
            m(1600, 900, 60, 32),
            m(3440, 1440, 100, 32),
        ];
        assert_eq!(closest_mode_at((2560, 1440), None, &modes), Some(2));
        assert_eq!(closest_mode_at((3440, 1440), None, &modes), Some(6));
        // 1600x1024 is nearest 1600x900 by area.
        assert_eq!(closest_mode_at((1600, 1024), None, &modes), Some(5));
        // 1920x1200 (16:10) has 1920x1080 nearest.
        assert_eq!(closest_mode_at((1920, 1200), None, &modes), Some(0));
        assert_eq!(closest_mode_at((640, 480), None, &[]), None);
    }

    #[test]
    fn a_refresh_rate_picks_among_equal_sizes() {
        let m = |w, h, hz: u32| MonitorMode {
            size: (w, h),
            refresh_mhz: hz * 1000,
            bit_depth: 32,
        };
        let modes = [m(1920, 1080, 60), m(1920, 1080, 144), m(1280, 720, 60)];
        assert_eq!(closest_mode_at((1920, 1080), None, &modes), Some(1));
        assert_eq!(closest_mode_at((1920, 1080), Some(60), &modes), Some(0));
        assert_eq!(closest_mode_at((1280, 720), Some(144), &modes), Some(2));
    }

    #[test]
    fn a_kept_window_place_opens_a_usable_window() {
        let full_hd = Rect {
            at: (0, 0),
            size: (1920, 1080),
        };
        let left = Rect {
            at: (-1280, 0),
            size: (1280, 1024),
        };
        let both = [full_hd, left];
        let open = |s: &str, monitors: &[Rect]| {
            parse_place(s).map(|p| {
                let (p, on) = fit_place(p, monitors);
                (p.to_string(), on)
            })
        };
        for (kept, opens, on, why) in [
            ("1200x700+100+50", "1200x700+100+50", Some(0), "as it was"),
            ("800x600+-1000+20", "800x600+-1000+20", Some(1), "left"),
            ("960x1040+-7+0", "960x1040+-7+0", Some(0), "snapped"),
            ("800x600+5000+20", "800x600", None, "its monitor is gone"),
            ("1200x700+1800+900", "1200x700+720+380", Some(0), "a corner"),
            ("800x600+100+-500", "800x600+100+0", Some(0), "title above"),
            ("9000x9000+10+10", "1920x1080+10+10", Some(0), "too large"),
            ("9000x9000", "1920x1080", None, "too large on Wayland"),
            ("1200x700", "1200x700", None, "Wayland"),
            (
                "800x600+2147483647+-2147483648",
                "800x600",
                None,
                "the ends of i32",
            ),
        ] {
            let want = Some((opens.to_string(), on));
            assert_eq!(open(kept, &both), want, "{kept}: {why}");
        }
        for bad in [
            "",
            "0x0+0+0",
            "1200x0+0+0",
            "-1200x-700+0+0",
            "100000x700+0+0",
            "99999999999x700",
            "1200x700+5",
            "1200x700+a+b",
            "1200x700+1+2+3",
        ] {
            assert_eq!(parse_place(bad), None, "{bad:?}");
        }
        let no_mode = Rect {
            at: (0, 0),
            size: (0, 0),
        };
        for unknown in [&[][..], &[no_mode]] {
            let as_kept = Some(("1200x700".to_string(), None));
            assert_eq!(open("1200x700+5+5", unknown), as_kept, "{unknown:?}");
        }
        assert_eq!(default_size((1920.0, 1080.0)), (1600.0, 900.0));
        let (w, h) = default_size((1280.0, 800.0));
        assert!(w < 1280.0 && h < 800.0, "a small laptop: {w}x{h}");
        assert_eq!(default_size((0.0, 0.0)), (1600.0, 900.0), "none known");
    }

    #[test]
    fn alt_enter_flips_r_fullscreen_as_a_boolean() {
        assert_eq!(toggled(0), 1);
        assert_eq!(toggled(1), 0);
        assert_eq!(toggled(2), 0);
    }

    #[test]
    fn cod2_lists_each_size_from_640_by_480_and_each_rate() {
        let m = |w, h, hz: u32| MonitorMode {
            size: (w, h),
            refresh_mhz: hz * 1000 - 40,
            bit_depth: 32,
        };
        let modes = [
            m(1920, 1080, 60),
            m(800, 600, 75),
            m(640, 400, 70),
            m(1920, 1080, 144),
            m(800, 600, 60),
        ];
        let (sizes, rates) = cod2_mode_lists(&modes);
        assert_eq!(sizes, ["800x600", "1920x1080"]);
        assert_eq!(rates, ["70 Hz", "60 Hz", "75 Hz", "144 Hz"]);
        assert_eq!(video_mode("800x600", 0, (0, 0)).size, Some((800, 600)));
    }

    /// As a Wayland output does.
    #[test]
    fn a_lone_mode_lists_the_standard_sizes_under_it() {
        let modes = [MonitorMode {
            size: (1920, 1080),
            refresh_mhz: 59_940,
            bit_depth: 32,
        }];
        let (sizes, rates) = cod2_mode_lists(&modes);
        assert_eq!(sizes.first().map(String::as_str), Some("640x480"));
        assert_eq!(sizes.last().map(String::as_str), Some("1920x1080"));
        assert!(sizes.contains(&"1280x720".to_string()));
        assert!(!sizes.iter().any(|s| s == "1920x1200" || s == "2560x1440"));
        assert_eq!(rates, ["60 Hz"]);
    }
}
