//! The two image replies: the Report card (what a finished session did and cost) and the
//! Stats card (how much volume the user has made). Pinsider's look: the dark ground with its
//! grid and purple light, one glass card, Manrope for words and JetBrains Mono for every
//! number, one accent colour. Drawn as SVG and rendered to PNG from embedded fonts only, so
//! a card looks the same on any machine and the SVG can be snapshot-tested.

use std::sync::{Arc, OnceLock};

use resvg::{tiny_skia, usvg};

pub const WIDTH: u32 = 1200;
pub const HEIGHT: u32 = 675;

const MANROPE_MEDIUM: &[u8] = include_bytes!("../assets/fonts/Manrope-Medium.ttf");
const MANROPE_BOLD: &[u8] = include_bytes!("../assets/fonts/Manrope-Bold.ttf");
const MANROPE_EXTRABOLD: &[u8] = include_bytes!("../assets/fonts/Manrope-ExtraBold.ttf");
const MONO_MEDIUM: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Medium.ttf");
const MONO_BOLD: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Bold.ttf");

// Pinsider tokens (PINSIDER-DESIGN-SYSTEM.md, section 4)
const TEXT: &str = "#f4f4f6";
const MUTED: &str = "#a0a3a7";
const DIM: &str = "#6c6f75";
const LINE: &str = "#26272c";
const BRAND_SOFT: &str = "#8077ff";
const BRAND_TINT: &str = "#bdb9ff";
const SUCCESS: &str = "#17a781";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Face {
    Sans500,
    Sans700,
    Sans800,
    Mono500,
    Mono700,
}

impl Face {
    fn bytes(self) -> &'static [u8] {
        match self {
            Self::Sans500 => MANROPE_MEDIUM,
            Self::Sans700 => MANROPE_BOLD,
            Self::Sans800 => MANROPE_EXTRABOLD,
            Self::Mono500 => MONO_MEDIUM,
            Self::Mono700 => MONO_BOLD,
        }
    }
    fn family(self) -> &'static str {
        match self {
            Self::Sans500 | Self::Sans700 | Self::Sans800 => "Manrope",
            Self::Mono500 | Self::Mono700 => "JetBrains Mono",
        }
    }
    fn weight(self) -> u16 {
        match self {
            Self::Sans500 | Self::Mono500 => 500,
            Self::Sans700 | Self::Mono700 => 700,
            Self::Sans800 => 800,
        }
    }
}

/// Advance width of `text` in px, from the font's own metrics (kerning ignored).
fn measure(text: &str, face: Face, size: f64, tracking: f64) -> f64 {
    let Ok(f) = ttf_parser::Face::parse(face.bytes(), 0) else { return 0.0 };
    let upem = f64::from(f.units_per_em());
    let n = text.chars().count() as f64;
    let adv: f64 = text.chars().map(|c| f.glyph_index(c).and_then(|g| f.glyph_hor_advance(g)).map_or(0.5 * upem, f64::from)).sum();
    adv / upem * size + tracking * (n - 1.0).max(0.0)
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[derive(Debug, Clone, Copy)]
enum Anchor {
    Start,
    End,
}

#[allow(clippy::too_many_arguments)]
fn text(x: f64, y: f64, s: &str, face: Face, size: f64, fill: &str, tracking: f64, anchor: Anchor) -> String {
    let a = match anchor {
        Anchor::Start => "start",
        Anchor::End => "end",
    };
    format!(
        r#"<text x="{x:.1}" y="{y:.1}" font-family="{}" font-weight="{}" font-size="{size}" fill="{fill}" letter-spacing="{tracking}" text-anchor="{a}">{}</text>"#,
        face.family(),
        face.weight(),
        esc(s)
    )
}

/// The pack's caption: 11px uppercase with 0.12em tracking, drawn larger for an image.
fn caption(x: f64, y: f64, s: &str, anchor: Anchor) -> String {
    text(x, y, &s.to_uppercase(), Face::Sans700, 14.0, DIM, 1.68, anchor)
}

#[derive(Debug, Clone, Copy)]
enum PillTone {
    Brand,
    Muted,
    Success,
}

/// The pack's pill (6px corners, uppercase, 0.12em tracking). Returns its SVG and width.
fn pill(x: f64, y: f64, label: &str, tone: PillTone) -> (String, f64) {
    let label = label.to_uppercase();
    let (size, track, pad) = (14.0, 1.68, 12.0);
    let w = measure(&label, Face::Sans700, size, track) + 2.0 * pad;
    let h = 30.0;
    let (fg, bg, border) = match tone {
        PillTone::Brand => (BRAND_TINT, "rgba(128,119,255,0.14)", "rgba(128,119,255,0.28)"),
        PillTone::Muted => (MUTED, "rgba(0,0,0,0)", "#34363c"),
        PillTone::Success => (SUCCESS, "rgba(23,167,129,0.12)", "rgba(23,167,129,0.35)"),
    };
    let svg = format!(
        r#"<rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h}" rx="6" fill="{bg}" stroke="{border}"/>{}"#,
        text(x + pad, y + 20.0, &label, Face::Sans700, size, fg, track, Anchor::Start)
    );
    (svg, w)
}

fn frame(handle: &str, body: &str) -> String {
    let mark =
        "M315.16 610.42h393.67v196.84H315.16zM708.84 216.74h196.84v393.67H708.84zM315.16 19.91h393.67v196.84H315.16zM118.33 216.74h196.84v787.35H118.33z";
    let lockup_x = 90.0;
    let word_w = measure("Pinsider", Face::Sans800, 26.0, -0.52);
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{WIDTH}" height="{HEIGHT}" viewBox="0 0 {WIDTH} {HEIGHT}">
<defs>
<pattern id="grid" width="48" height="48" patternUnits="userSpaceOnUse"><path d="M48 0H0V48" fill="none" stroke="rgba(255,255,255,0.03)" stroke-width="1"/></pattern>
<radialGradient id="a1" cx="0.38" cy="0.42" r="0.5"><stop offset="0" stop-color="#4d42fc" stop-opacity="0.24"/><stop offset="1" stop-color="#4d42fc" stop-opacity="0"/></radialGradient>
<radialGradient id="a2" cx="0.7" cy="0.62" r="0.4"><stop offset="0" stop-color="#645aff" stop-opacity="0.16"/><stop offset="1" stop-color="#645aff" stop-opacity="0"/></radialGradient>
<radialGradient id="a3" cx="0.6" cy="0.25" r="0.28"><stop offset="0" stop-color="#f03277" stop-opacity="0.07"/><stop offset="1" stop-color="#f03277" stop-opacity="0"/></radialGradient>
<linearGradient id="card" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#1b1c22" stop-opacity="0.92"/><stop offset="1" stop-color="#14151a" stop-opacity="0.92"/></linearGradient>
</defs>
<rect width="{WIDTH}" height="{HEIGHT}" fill="#0b0b0d"/>
<rect width="{WIDTH}" height="{HEIGHT}" fill="url(#grid)"/>
<rect width="{WIDTH}" height="{HEIGHT}" fill="url(#a1)"/>
<rect width="{WIDTH}" height="{HEIGHT}" fill="url(#a2)"/>
<rect width="{WIDTH}" height="{HEIGHT}" fill="url(#a3)"/>
<g transform="translate(56 50) scale(0.02845) translate(-118.33 -19.91)"><path fill="{TEXT}" d="{mark}"/></g>
{word}
{section}
{handle}
<rect x="40" y="112" width="1120" height="523" rx="22" fill="url(#card)" stroke="rgba(255,255,255,0.09)"/>
<line x1="62" y1="112.5" x2="1138" y2="112.5" stroke="rgba(255,255,255,0.06)"/>
{body}
</svg>"##,
        word = text(lockup_x, 76.0, "Pinsider", Face::Sans800, 26.0, TEXT, -0.52, Anchor::Start),
        section = text(lockup_x + word_w + 11.0, 76.0, "/Pinmaker", Face::Sans700, 18.0, BRAND_SOFT, 0.18, Anchor::Start),
        handle = if handle.is_empty() { String::new() } else { text(1144.0, 76.0, &format!("@{handle}"), Face::Sans700, 20.0, MUTED, 0.0, Anchor::End) },
    )
}

/// A figure in the grid: caption over a mono value.
fn cell(x: f64, y: f64, label: &str, value: &str, fill: &str) -> String {
    format!("{}{}", caption(x, y, label, Anchor::Start), text(x, y + 40.0, value, Face::Mono700, 30.0, fill, -0.3, Anchor::Start))
}

/// 1234567 -> "1,234,567"
pub(crate) fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn usd(v: f64) -> String {
    let neg = v <= -0.005;
    let r = v.abs();
    let body = if r >= 1_000.0 { group(r.round() as u64) } else { format!("{r:.2}") };
    format!("{}${body}", if neg { "-" } else { "" })
}

pub fn usd_whole(v: f64) -> String {
    format!("${}", group(v.max(0.0).round() as u64))
}

pub fn duration(ms: i64) -> String {
    let m = (ms.max(0) / 60_000) as u64;
    if m < 60 {
        format!("{m} min")
    } else if m < 48 * 60 {
        format!("{} h {:02} min", m / 60, m % 60)
    } else {
        format!("{} d {} h", m / 1440, (m % 1440) / 60)
    }
}

/// "Nov 26, 2026, 14:05 UTC" without a date library (civil-from-days).
pub fn when(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{} {d}, {y}, {:02}:{:02} UTC", MONTHS[(m - 1) as usize], rem / 3600, rem % 3600 / 60)
}

/// What a finished session did and cost.
#[derive(Debug, Clone, PartialEq)]
pub struct ReportCard {
    pub handle: String,
    pub market: String,
    pub paper: bool,
    pub volume_usd: f64,
    pub fills: u64,
    pub maker_share: f64,
    pub fees_usd: f64,
    pub cashback_usd: f64,
    /// Everything the session cost, flat at the end: fees after cashback plus price moves.
    /// Negative when it made money.
    pub total_cost_usd: f64,
    pub cost_per_million_usd: Option<f64>,
    pub tickets: f64,
    pub duration_ms: i64,
    pub ended: String,
    pub finished_ms: i64,
}

pub fn report_svg(c: &ReportCard) -> String {
    let mut b = String::new();
    let (p1, w1) = pill(84.0, 146.0, "Session report", PillTone::Brand);
    let (p2, w2) = pill(84.0 + w1 + 10.0, 146.0, &c.market, PillTone::Muted);
    let (p3, _) = pill(84.0 + w1 + w2 + 20.0, 146.0, if c.paper { "Paper" } else { "Live" }, if c.paper { PillTone::Muted } else { PillTone::Success });
    b.push_str(&p1);
    b.push_str(&p2);
    b.push_str(&p3);
    b.push_str(&caption(84.0, 236.0, "Volume", Anchor::Start));
    b.push_str(&text(80.0, 318.0, &usd_whole(c.volume_usd), Face::Mono700, 84.0, TEXT, -1.6, Anchor::Start));
    let profit = c.total_cost_usd < -0.005;
    b.push_str(&caption(1116.0, 236.0, if profit { "Result" } else { "Total cost" }, Anchor::End));
    let cost_text = if profit { format!("+{}", usd(-c.total_cost_usd)) } else { usd(c.total_cost_usd.max(0.0)) };
    b.push_str(&text(1116.0, 300.0, &cost_text, Face::Mono700, 52.0, if profit { SUCCESS } else { BRAND_TINT }, -0.8, Anchor::End));
    if let Some(per) = c.cost_per_million_usd {
        b.push_str(&text(1116.0, 334.0, &format!("{} per $1M", usd_whole(per.max(0.0))), Face::Sans500, 17.0, MUTED, 0.0, Anchor::End));
    }
    b.push_str(&format!(r#"<line x1="84" y1="372" x2="1116" y2="372" stroke="{LINE}"/>"#));
    let col = (1116.0 - 84.0) / 4.0;
    let row1 = [
        ("Fees", usd(c.fees_usd), TEXT),
        ("Cashback", usd(c.cashback_usd), SUCCESS),
        ("Pop Tickets", format!("{:.2}", c.tickets), BRAND_TINT),
        ("Fills", group(c.fills), TEXT),
    ];
    for (i, (l, v, f)) in row1.iter().enumerate() {
        b.push_str(&cell(84.0 + col * i as f64, 412.0, l, v, f));
    }
    let row2 = [("Maker share", format!("{:.0}%", c.maker_share * 100.0)), ("Duration", duration(c.duration_ms))];
    for (i, (l, v)) in row2.iter().enumerate() {
        b.push_str(&cell(84.0 + col * i as f64, 500.0, l, v, TEXT));
    }
    b.push_str(&caption(84.0 + col * 2.0, 500.0, "Ended", Anchor::Start));
    b.push_str(&text(84.0 + col * 2.0, 538.0, &c.ended, Face::Sans700, 24.0, TEXT, 0.0, Anchor::Start));
    let note =
        if c.paper { "Paper session on live PopDEX prices. Cashback is an estimate." } else { "Live on PopDEX. Cashback is an estimate until PopDEX pays it." };
    b.push_str(&text(84.0, 604.0, note, Face::Sans500, 15.0, DIM, 0.0, Anchor::Start));
    b.push_str(&text(1116.0, 604.0, &when(c.finished_ms), Face::Mono500, 15.0, DIM, 0.0, Anchor::End));
    frame(&c.handle, &b)
}

/// How much volume the user has made.
#[derive(Debug, Clone, PartialEq)]
pub struct StatsCard {
    pub handle: String,
    pub paper: bool,
    /// Market filter, if the question named one.
    pub market: Option<String>,
    pub today_usd: f64,
    pub week_usd: f64,
    pub epoch_usd: f64,
    pub all_usd: f64,
    pub fees_usd: f64,
    pub cashback_usd: f64,
    pub cost_per_million_usd: Option<f64>,
    pub fills: u64,
    /// Tickets this epoch: PopDEX's count for live, an estimate for paper.
    pub tickets: f64,
    pub per_ticket_usd: f64,
    pub vip_level: Option<u8>,
    pub generated_ms: i64,
}

pub fn stats_svg(c: &StatsCard) -> String {
    let mut b = String::new();
    let (p1, w1) = pill(84.0, 146.0, "Your volume", PillTone::Brand);
    let mut x = 84.0 + w1 + 10.0;
    if let Some(m) = &c.market {
        let (p, w) = pill(x, 146.0, m, PillTone::Muted);
        b.push_str(&p);
        x += w + 10.0;
    }
    let (p3, _) = pill(x, 146.0, if c.paper { "Paper" } else { "Live" }, if c.paper { PillTone::Muted } else { PillTone::Success });
    b.push_str(&p1);
    b.push_str(&p3);
    b.push_str(&caption(84.0, 236.0, "This epoch", Anchor::Start));
    b.push_str(&text(80.0, 318.0, &usd_whole(c.epoch_usd), Face::Mono700, 84.0, TEXT, -1.6, Anchor::Start));
    b.push_str(&caption(1116.0, 236.0, if c.paper { "Pop Tickets, estimated" } else { "Pop Tickets" }, Anchor::End));
    let t = if c.paper { format!("{:.1}", c.tickets) } else { format!("{:.0}", c.tickets) };
    b.push_str(&text(1116.0, 300.0, &t, Face::Mono700, 52.0, BRAND_TINT, -0.8, Anchor::End));
    b.push_str(&text(1116.0, 334.0, &format!("one per {}", usd_whole(c.per_ticket_usd)), Face::Sans500, 17.0, MUTED, 0.0, Anchor::End));
    b.push_str(&format!(r#"<line x1="84" y1="372" x2="1116" y2="372" stroke="{LINE}"/>"#));
    let col = (1116.0 - 84.0) / 4.0;
    let row1 = [
        ("Today", usd_whole(c.today_usd), TEXT),
        ("This week", usd_whole(c.week_usd), TEXT),
        ("All time", usd_whole(c.all_usd), TEXT),
        ("VIP level", c.vip_level.map_or("-".into(), |v| v.to_string()), TEXT),
    ];
    for (i, (l, v, f)) in row1.iter().enumerate() {
        b.push_str(&cell(84.0 + col * i as f64, 412.0, l, v, f));
    }
    let row2 = [
        ("Fees", usd(c.fees_usd), TEXT),
        ("Cashback", usd(c.cashback_usd), SUCCESS),
        ("Cost per $1M", c.cost_per_million_usd.map_or("-".into(), |v| usd_whole(v.max(0.0))), BRAND_TINT),
        ("Fills", group(c.fills), TEXT),
    ];
    for (i, (l, v, f)) in row2.iter().enumerate() {
        b.push_str(&cell(84.0 + col * i as f64, 500.0, l, v, f));
    }
    let note = if c.paper {
        "Paper sessions on live PopDEX prices. Fees and cost are all time."
    } else {
        "Live on PopDEX. Fees and cost are all time; cashback is an estimate."
    };
    b.push_str(&text(84.0, 604.0, note, Face::Sans500, 15.0, DIM, 0.0, Anchor::Start));
    b.push_str(&text(1116.0, 604.0, &when(c.generated_ms), Face::Mono500, 15.0, DIM, 0.0, Anchor::End));
    frame(&c.handle, &b)
}

fn options() -> &'static usvg::Options<'static> {
    static OPTS: OnceLock<usvg::Options<'static>> = OnceLock::new();
    OPTS.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        for f in [MANROPE_MEDIUM, MANROPE_BOLD, MANROPE_EXTRABOLD, MONO_MEDIUM, MONO_BOLD] {
            db.load_font_data(f.to_vec());
        }
        usvg::Options { font_family: "Manrope".into(), fontdb: Arc::new(db), ..usvg::Options::default() }
    })
}

#[derive(Debug, thiserror::Error)]
pub enum CardError {
    #[error("svg: {0}")]
    Svg(String),
    #[error("png: {0}")]
    Png(String),
}

/// Renders a card's SVG to PNG bytes.
pub fn render_png(svg: &str) -> Result<Vec<u8>, CardError> {
    let tree = usvg::Tree::from_str(svg, options()).map_err(|e| CardError::Svg(e.to_string()))?;
    let mut pixmap = tiny_skia::Pixmap::new(WIDTH, HEIGHT).ok_or_else(|| CardError::Png("pixmap".into()))?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pixmap.as_mut());
    pixmap.encode_png().map_err(|e| CardError::Png(e.to_string()))
}
