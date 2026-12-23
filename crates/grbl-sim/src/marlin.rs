//! A stand-in for Marlin firmware with a laser, for PiLight's tests: whole lines only, one `ok` each, a queue of moves,
//! the laser switched as Marlin's documentation says (marlinfw.org: M3, M5, M106, "Laser and Spindle Control").
//! It keeps what matters for safety: whether the beam was ever on with the head standing still, or on a rapid.

use std::collections::VecDeque;

/// Moves Marlin plans ahead, and lines it holds before it looks at them (its usual build).
const MOVES: usize = 16;
const LINES: usize = 4;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Laser {
    Standard,
    Inline,
}

#[derive(Clone, Copy)]
struct Move {
    to: [f64; 3],
    /// mm/min
    feed: f64,
    /// the beam during it (0: off)
    power: f64,
    /// M106's, which goes with the moves after it
    fan: f64,
    rapid: bool,
}

pub struct Marlin {
    /// built with EMERGENCY_PARSER: M410 and M112 are taken as they arrive
    pub emergency: bool,
    /// it says "sys_staus…" and an `ok` nobody asked for, every so many seconds (as a Snapmaker does)
    pub chatter: Option<f64>,
    /// what the beam is on: M3 (true) or the fan output (false)
    pub on_m3: bool,
    line: Vec<u8>,
    lines: VecDeque<String>,
    out: String,
    moves: VecDeque<Move>,
    pos: [f64; 3],
    planned: [f64; 3],
    feed: f64,
    relative: bool,
    laser: Laser,
    inline_power: f64,
    /// M3 S / M106 S: on until told otherwise
    held: f64,
    dwell: f64,
    homing: bool,
    busy_for: f64,
    since_chatter: f64,
    /// seconds the beam was on with the head standing still
    pub still_burn_s: f64,
    /// mm burned, and mm burned on G0 moves
    pub burned_mm: f64,
    pub rapid_burn_mm: f64,
    /// every line it carried out, in order
    pub done: Vec<String>,
}

impl Marlin {
    pub fn new(emergency: bool) -> Self {
        Marlin {
            emergency, chatter: None, on_m3: true, line: vec![], lines: VecDeque::new(), out: "start\necho:Marlin 2.1.2\n".into(), moves: VecDeque::new(),
            pos: [0.0; 3], planned: [0.0; 3], feed: 1500.0, relative: false, laser: Laser::Standard, inline_power: 0.0, held: 0.0, dwell: 0.0, homing: false,
            busy_for: 0.0, since_chatter: 0.0, still_burn_s: 0.0, burned_mm: 0.0, rapid_burn_mm: 0.0, done: vec![],
        }
    }
    pub fn take_output(&mut self) -> String {
        std::mem::take(&mut self.out)
    }
    pub fn pos(&self) -> [f64; 3] {
        self.pos
    }
    pub fn moving(&self) -> bool {
        !self.moves.is_empty()
    }
    /// the beam, as it is now
    pub fn beam(&self) -> f64 {
        match (self.laser, self.moves.front()) {
            (_, Some(m)) if !self.on_m3 => m.fan,
            (Laser::Standard, _) => self.held,
            (Laser::Inline, Some(m)) => m.power,
            // the documentation doesn't say it goes off by itself when the moves run out: count on the worst
            (Laser::Inline, None) => self.inline_power,
        }
    }
    pub fn feed_bytes(&mut self, b: &[u8]) {
        for &c in b {
            if c != b'\n' && c != b'\r' {
                self.line.push(c);
                continue;
            }
            let l = String::from_utf8_lossy(&std::mem::take(&mut self.line)).trim().to_string();
            if l.is_empty() {
                continue;
            }
            if self.emergency && l == "M410" {
                self.quickstop();
            }
            self.lines.push_back(l);
            // what doesn't fit in its line buffer waits in the serial one
            let waiting = self.lines.iter().skip(LINES).map(|l| l.len() + 1).sum::<usize>();
            assert!(waiting <= 128, "more than Marlin has room for");
        }
        self.run();
    }
    fn quickstop(&mut self) {
        self.moves.clear();
        self.planned = self.pos;
        self.dwell = 0.0;
        self.homing = false;
    }

    pub fn tick(&mut self, mut dt: f64) {
        self.since_chatter += dt;
        if self.chatter.is_some_and(|c| self.since_chatter > c) {
            self.since_chatter = 0.0;
            self.out += "sys_staus: 0, state: 0\nok\n";
        }
        self.busy_for = if self.lines.is_empty() { 0.0 } else { self.busy_for + dt };
        if self.busy_for > 2.0 {
            self.busy_for = 0.0;
            self.out += "echo:busy: processing\n";
        }
        while dt > 0.0 {
            let Some(m) = self.moves.front().copied() else {
                if self.beam() > 0.0 {
                    self.still_burn_s += dt;
                }
                self.dwell = (self.dwell - dt).max(0.0);
                break;
            };
            let d = (0..3).map(|i| (m.to[i] - self.pos[i]).powi(2)).sum::<f64>().sqrt();
            let v = m.feed / 60.0;
            let go = d.min(v * dt);
            if self.beam() > 0.0 {
                self.burned_mm += go;
                self.rapid_burn_mm += if m.rapid { go } else { 0.0 };
            }
            if go >= d - 1e-9 {
                self.pos = m.to;
                self.moves.pop_front();
            } else {
                for i in 0..3 {
                    self.pos[i] += (m.to[i] - self.pos[i]) * go / d;
                }
            }
            dt -= if v > 0.0 { (go / v).max(1e-6) } else { dt };
            self.run();
        }
        self.run();
    }

    /// Carry out the waiting lines, as far as they don't have to wait.
    fn run(&mut self) {
        while let Some(l) = self.lines.front().cloned() {
            if self.dwell > 0.0 {
                return;
            }
            let word = |c: char| l.split_whitespace().skip(1).find(|w| w.starts_with(c)).and_then(|w| w[1..].parse::<f64>().ok());
            let has = |c: char| l.split_whitespace().skip(1).any(|w| w.starts_with(c));
            let code = l.split_whitespace().next().unwrap_or("").to_string();
            let waits = matches!(code.as_str(), "M5" | "M400" | "G4" | "G28") || (code == "M3" && !has('I'));
            if waits && !self.moves.is_empty() {
                return;
            }
            let mut unknown = false;
            match code.as_str() {
                "G0" | "G1" => {
                    if self.moves.len() >= MOVES {
                        return;
                    }
                    let rapid = code == "G0";
                    self.feed = word('F').unwrap_or(self.feed);
                    if self.laser == Laser::Inline {
                        self.inline_power = if rapid { 0.0 } else { word('S').unwrap_or(self.inline_power) };
                    }
                    for (i, c) in ['X', 'Y', 'Z'].into_iter().enumerate() {
                        if let Some(v) = word(c) {
                            self.planned[i] = if self.relative { self.planned[i] + v } else { v };
                        }
                    }
                    self.moves.push_back(Move { to: self.planned, feed: self.feed, power: self.inline_power, fan: self.held, rapid });
                }
                "G4" => self.dwell = word('P').unwrap_or(0.0) / 1000.0 + word('S').unwrap_or(0.0),
                "G28" => {
                    if !self.homing {
                        self.homing = true;
                        self.planned[0] = 0.0;
                        self.planned[1] = 0.0;
                        self.moves.push_back(Move { to: self.planned, feed: 3000.0, power: 0.0, fan: 0.0, rapid: true });
                        return;
                    }
                    self.homing = false;
                }
                "G90" => self.relative = false,
                "G91" => self.relative = true,
                "G92" => {
                    for (i, c) in ['X', 'Y', 'Z'].into_iter().enumerate() {
                        if let Some(v) = word(c) {
                            (self.planned[i], self.pos[i]) = (v, v);
                        }
                    }
                }
                "M3" if self.on_m3 => {
                    if has('I') {
                        self.laser = Laser::Inline;
                    } else {
                        self.held = word('S').unwrap_or(255.0);
                    }
                }
                "M5" if self.on_m3 => {
                    self.held = 0.0;
                    self.inline_power = 0.0;
                    if has('I') {
                        self.laser = Laser::Standard;
                    }
                }
                "M106" if !self.on_m3 => self.held = word('S').unwrap_or(255.0),
                "M107" if !self.on_m3 => self.held = 0.0,
                "M410" => self.quickstop(),
                "M114" => self.out += &format!("X:{:.2} Y:{:.2} Z:{:.2} E:0.00 Count X:0 Y:0 Z:0\n", self.planned[0], self.planned[1], self.planned[2]),
                "M115" => self.out += &format!("FIRMWARE_NAME:Marlin 2.1.2 (pretend) MACHINE_TYPE:Test\nCap:SERIAL_XON_XOFF:0\nCap:EMERGENCY_PARSER:{}\n", self.emergency as u8),
                "M118" => self.out += &format!("{}\n", l[4..].trim()),
                "G21" | "M400" | "M106" | "M107" => {}
                _ => unknown = true,
            }
            if unknown {
                self.out += &format!("echo:Unknown command: \"{l}\"\n");
            }
            self.out += "ok\n";
            self.lines.pop_front();
            self.busy_for = 0.0;
            self.done.push(l);
        }
    }
}
