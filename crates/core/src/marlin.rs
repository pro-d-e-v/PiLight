//! G-code for Marlin firmware (3D printers with a laser head, Snapmaker). Written from Marlin's own documentation
//! (marlinfw.org: "Laser and Spindle Control", M3, M5, M106, G4, G28). Not yet run on a real one (2026-12-23).
//!
//! PiLight writes its jobs, frames and moves as GRBL G-code; `Marlin` turns them, line by line, into what Marlin takes:
//! - **power on each move**: with `M3 I` the S on a G1 is that move's power, and a G0 is always off. PiLight states S on
//!   every G1, so no move can run at a power left over from another;
//! - **the G on every line**: Marlin doesn't carry a G0/G1 on to the next line unless it was built to;
//! - **F on rapids**: Marlin has no rapid speed of its own, a G0 goes at the last F;
//! - no `$` lines and no M2.
//!
//! What it writes reads back as itself, so a job already in Marlin's form goes through unchanged.

use crate::gcode::num;
use crate::machine::Machine;

/// How the firmware switches the laser (Device Settings ▸ Controller, the driver's `laserPower` option).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    /// `M3 I`, then S on every move
    Inline,
    /// `M3 S…` before a cut and `M5` after it: Marlin stops the head for each
    OnOff,
    /// the laser is on the fan output: `M106 S…` / `M107`
    Fan,
}

impl Switch {
    pub fn of(m: &Machine) -> Self {
        match m.option("laserPower") {
            "onOff" => Switch::OnOff,
            "fan" => Switch::Fan,
            _ => Switch::Inline,
        }
    }
    /// The beam off, once the moves before it are done.
    pub fn off(self) -> &'static str {
        if self == Switch::Fan { "M107" } else { "M5" }
    }
    /// The beam ready for the next move, at power `s` (none on `Inline`: each move brings its own).
    pub fn on(self, s: i64) -> String {
        match self {
            Switch::Inline => "M3 I S0".into(),
            Switch::OnOff => format!("M3 S{s}"),
            Switch::Fan => format!("M106 S{s}"),
        }
    }
}

/// The words of a line: letter and number ("I" alone has none).
pub fn words(line: &str) -> Vec<(char, Option<f64>)> {
    let mut out: Vec<(char, String)> = Vec::new();
    for c in line.chars().filter(|c| !c.is_whitespace()) {
        if c.is_ascii_alphabetic() {
            out.push((c.to_ascii_uppercase(), String::new()));
        } else if let Some(w) = out.last_mut() {
            w.1.push(c);
        }
    }
    out.into_iter().map(|(l, n)| (l, n.parse().ok())).collect()
}

/// The two GRBL `$` commands PiLight's own buttons send, as Marlin has them: a jog (laser off) and homing.
pub fn from_grbl(line: &str) -> Option<Vec<String>> {
    if line.trim() == "$H" {
        return Some(vec!["G28 X Y".into()]);
    }
    let w = words(line.trim().strip_prefix("$J=")?);
    let rel = !w.contains(&('G', Some(90.0)));
    let mut l = "G0".to_string();
    for (c, v) in w.iter().filter(|x| matches!(x.0, 'X' | 'Y' | 'Z' | 'A' | 'F')) {
        l += &format!(" {c}{}", num((*v)?));
    }
    Some(vec![if rel { "G91" } else { "G90" }.into(), l, "G90".into()])
}

pub struct Marlin {
    how: Switch,
    /// mm/min of a rapid move
    rapid: f64,
    /// the job's own G0–G3, S, F and whether M3 / M4 is on
    motion: u8,
    s: f64,
    f: f64,
    armed: bool,
    /// `M3 I` was sent, and not yet undone (`M5 I`)
    inline: bool,
    /// what the laser was last told: F, and the power it's on at (`OnOff`, `Fan`; 0: off)
    told_f: f64,
    on: i64,
}

impl Marlin {
    pub fn new(m: &Machine) -> Self {
        Marlin { how: Switch::of(m), rapid: m.max_rate.max(1.0), motion: 0, s: 0.0, f: 0.0, armed: false, inline: false, told_f: 0.0, on: 0 }
    }

    pub fn all<'a>(m: &Machine, lines: impl IntoIterator<Item = &'a str>) -> Vec<String> {
        let mut t = Marlin::new(m);
        lines.into_iter().flat_map(|l| t.line(l)).collect()
    }

    /// One line of the job, as the lines Marlin gets (none, one or two).
    pub fn line(&mut self, raw: &str) -> Vec<String> {
        let line = raw.split(';').next().unwrap_or("").trim();
        if line.is_empty() {
            // a comment stays, for the saved file
            return if raw.trim().is_empty() { vec![] } else { vec![raw.trim().to_string()] };
        }
        if let Some(l) = from_grbl(line) {
            // a jog brings its own speed
            self.told_f = 0.0;
            return l;
        }
        if line.contains('$') || !line.starts_with(|c: char| c.is_ascii_alphabetic()) {
            return vec![];
        }
        let w = words(line);
        let g = w.iter().filter(|x| x.0 == 'G').filter_map(|x| x.1).map(|v| (v * 10.0).round() as i32).collect::<Vec<_>>();
        let code = w.iter().find(|x| x.0 == 'M').and_then(|x| x.1).map(|v| v as i32);
        let val = |l: char| w.iter().find(|x| x.0 == l).and_then(|x| x.1);
        match code {
            Some(3 | 4) => {
                self.armed = true;
                self.s = val('S').unwrap_or(self.s);
                // on where it's told on: `OnOff` and `Fan` wait for the first cut, so the beam never stands still for it
                self.inline = self.how == Switch::Inline;
                return if self.inline { vec![self.how.on(0)] } else { vec![] };
            }
            Some(5) => {
                let undo = std::mem::take(&mut self.inline);
                (self.armed, self.on) = (false, 0);
                // `M5 I` (Marlin back to a plain M3) goes with the M5 before it
                return match (undo, w.iter().any(|x| x.0 == 'I')) {
                    (true, _) => vec!["M5".into(), "M5 I".into()],
                    (false, true) => vec![],
                    (false, false) => vec![self.how.off().into()],
                };
            }
            Some(2 | 30) => return vec![],
            Some(106) if self.how == Switch::Fan => {
                (self.armed, self.s) = (true, val('S').unwrap_or(255.0));
                return vec![];
            }
            Some(107) if self.how == Switch::Fan => {
                (self.armed, self.on) = (false, 0);
                return vec![line.to_string()];
            }
            // anything else the laser's own G-code blocks say: as written
            Some(_) => return vec![line.to_string()],
            None => {}
        }
        for v in &g {
            if let 0 | 10 | 20 | 30 = v {
                self.motion = (v / 10) as u8;
            }
        }
        let moves = w.iter().any(|x| matches!(x.0, 'X' | 'Y' | 'Z' | 'A'));
        let other = g.iter().any(|v| !matches!(v, 0 | 10 | 20 | 30 | 900 | 910 | 210 | 200));
        if let Some(s) = val('S').filter(|_| !other) {
            self.s = s;
        }
        if let Some(f) = val('F').filter(|_| !other) {
            self.f = f;
        }
        if !moves || other {
            // G21, G90, G92 X0, G4, G28 …
            let bare = !g.is_empty() && g.iter().all(|v| matches!(v, 0 | 10 | 20 | 30));
            return if g.is_empty() || bare { vec![] } else { vec![line.to_string()] };
        }
        let mut out = Vec::new();
        for (v, code) in [(900, "G90"), (910, "G91"), (200, "G20"), (210, "G21")] {
            if g.contains(&v) {
                out.push(code.to_string());
            }
        }
        let cuts = self.motion != 0;
        let power = if cuts && self.armed { self.s.round().max(0.0) as i64 } else { 0 };
        if self.how != Switch::Inline && power != self.on {
            out.push(if power == 0 { self.how.off().into() } else { self.how.on(power) });
            self.on = power;
        }
        let mut l = format!("G{}", self.motion);
        for (c, v) in w.iter().filter(|x| matches!(x.0, 'X' | 'Y' | 'Z' | 'A' | 'I' | 'J' | 'R')) {
            if let Some(v) = v {
                l += &format!(" {c}{}", num(*v));
            }
        }
        if cuts && self.how == Switch::Inline {
            l += &format!(" S{power}");
        }
        // a rapid goes at its own F if it has one (a jog's, a frame's way back)
        let f = if cuts { self.f } else { val('F').unwrap_or(self.rapid) };
        if f > 0.0 && f != self.told_f {
            l += &format!(" F{}", num(f));
            self.told_f = f;
        }
        out.push(l);
        out
    }
}

/// The job as G-code for a Marlin laser.
pub fn emit(job: &crate::plan::Job, m: &Machine) -> String {
    // straight lines only: G2 / G3 are a build option of Marlin's
    let m = Machine { arc_fitting: false, dynamic_power: false, gcode: crate::machine::GcodeBlocks { fire_codes: true, ..m.gcode.clone() }, ..m.clone() };
    let lines = Marlin::all(&m, crate::gcode::emit_grbl(job, &m).lines());
    lines.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn laser(how: &str) -> Machine {
        Machine { s_max: 255.0, max_rate: 6000.0, options: [("laserPower".to_string(), how.to_string())].into(), ..Default::default() }
    }
    const JOB: &str = "G21\nG90\nM4 S0\nM8\nG0X10Y10\nG1X20S128F600\nX20Y20\nG1X30S0\nG0X0Y0\nG1X5S64\nM9\nM5\nG0 X0 Y0\nM2";

    #[test]
    fn power_is_on_every_move_and_rapids_have_their_speed() {
        let g = Marlin::all(&laser("inline"), JOB.lines());
        assert_eq!(g, [
            "G21", "G90", "M3 I S0", "M8", "G0 X10 Y10 F6000", "G1 X20 S128 F600", "G1 X20 Y20 S128", "G1 X30 S0",
            "G0 X0 Y0 F6000", "G1 X5 S64 F600", "M9", "M5", "M5 I", "G0 X0 Y0 F6000",
        ]);
    }

    #[test]
    fn switched_lasers_are_off_for_every_rapid() {
        let g = Marlin::all(&laser("onOff"), JOB.lines());
        assert_eq!(g, [
            "G21", "G90", "M8", "G0 X10 Y10 F6000", "M3 S128", "G1 X20 F600", "G1 X20 Y20", "M5", "G1 X30",
            "G0 X0 Y0 F6000", "M3 S64", "G1 X5 F600", "M9", "M5", "G0 X0 Y0 F6000",
        ]);
        let f = Marlin::all(&laser("fan"), JOB.lines());
        assert_eq!(f, g.iter().map(|l| if l == "M5" { "M107".into() } else { l.replace("M3 S", "M106 S") }).collect::<Vec<_>>());
    }

    #[test]
    fn its_own_output_goes_through_unchanged() {
        for how in ["inline", "onOff", "fan"] {
            let m = laser(how);
            let g = Marlin::all(&m, JOB.lines());
            assert_eq!(Marlin::all(&m, g.iter().map(|s| s.as_str())), g, "{how}");
        }
    }

    #[test]
    fn a_frame_has_the_laser_off_unless_it_asks_for_it() {
        let m = laser("inline");
        assert_eq!(Marlin::all(&m, ["G90", "M5", "G1 X5.000 Y0.000 F3000", "G1 X5.000 Y5.000 F3000"]), ["G90", "M5", "G1 X5 Y0 S0 F3000", "G1 X5 Y5 S0"]);
        assert_eq!(Marlin::all(&m, ["M5", "G0 X5 Y0", "M3 S3", "G1 X5 Y5 F3000", "M5"]), ["M5", "G0 X5 Y0 F6000", "M3 I S0", "G1 X5 Y5 S3 F3000", "M5", "M5 I"]);
    }

    #[test]
    fn jogs_and_homing_from_the_buttons() {
        assert_eq!(from_grbl("$J=G91 G21 X-5.000 Y0.000 F3000").unwrap(), ["G91", "G0 X-5 Y0 F3000", "G90"]);
        assert_eq!(from_grbl("$H").unwrap(), ["G28 X Y"]);
        assert!(from_grbl("$X").is_none() && from_grbl("G0 X5").is_none());
    }

    #[test]
    fn what_the_users_own_blocks_say_stays() {
        let m = laser("inline");
        assert_eq!(Marlin::all(&m, ["G28 X Y", "G4 P500", "M106 S255", "G92 X0 Y0", "$H", "$X", "; note", "M117 Go"]), ["G28 X Y", "G4 P500", "M106 S255", "G92 X0 Y0", "G28 X Y", "; note", "M117 Go"]);
    }
}
