//! The Marlin session on the stand-in laser (`grbl_sim::marlin`), as the app runs it.

use super::*;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use tauri::test::MockRuntime;
use tauri::Listener;

type Laser = Arc<Mutex<grbl_sim::marlin::Marlin>>;
type Log = Arc<Mutex<Vec<(String, String)>>>;

struct Wire {
    laser: Laser,
    last: Instant,
    speed: f64,
}
impl Link for Wire {
    fn describe(&self) -> String {
        "stand-in".into()
    }
    fn write_all(&mut self, b: &[u8]) -> std::io::Result<()> {
        self.laser.lock().unwrap().feed_bytes(b);
        Ok(())
    }
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut l = self.laser.lock().unwrap();
        l.tick(self.last.elapsed().as_secs_f64() * self.speed);
        self.last = Instant::now();
        let out = l.take_output();
        drop(l);
        buf[..out.len()].copy_from_slice(out.as_bytes());
        if out.is_empty() {
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(out.len())
    }
}

struct Run {
    laser: Laser,
    log: Log,
    tx: Sender<Cmd>,
    thread: std::thread::JoinHandle<()>,
    _app: tauri::App<MockRuntime>,
}

fn start(how: &str, speed: f64, set: impl FnOnce(&mut grbl_sim::marlin::Marlin)) -> Run {
    let app = tauri::test::mock_app();
    let log: Log = Default::default();
    for n in ["laser-console", "laser-progress", "laser-status", "laser-alert"] {
        let log = log.clone();
        app.handle().listen_any(n, move |e| log.lock().unwrap().push((n.to_string(), e.payload().to_string())));
    }
    let mut m = grbl_sim::marlin::Marlin::new(true);
    m.on_m3 = how != "fan";
    set(&mut m);
    let laser = Arc::new(Mutex::new(m));
    let machine = Machine { bed_w: 200.0, bed_h: 200.0, max_rate: 6000.0, s_max: 255.0, options: [("laserPower".to_string(), how.to_string())].into(), ..Default::default() };
    let (tx, rx) = channel();
    let wire = Box::new(Wire { laser: laser.clone(), last: Instant::now(), speed });
    let h = app.handle().clone();
    let thread = std::thread::spawn(move || run_marlin(h, wire, machine, rx));
    let r = Run { laser, log, tx, thread, _app: app };
    r.wait("connected", |r| r.said("laser-status", "\"hasPos\":true"));
    r
}

impl Run {
    fn said(&self, name: &str, text: &str) -> bool {
        self.log.lock().unwrap().iter().any(|(n, p)| n == name && p.contains(text))
    }
    fn state(&self) -> String {
        let log = self.log.lock().unwrap();
        let p = &log.iter().rev().find(|(n, _)| n == "laser-status").unwrap().1;
        serde_json::from_str::<serde_json::Value>(p).unwrap()["data"]["state"].as_str().unwrap().to_string()
    }
    fn wait(&self, what: &str, ok: impl Fn(&Run) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !ok(self) {
            assert!(Instant::now() < end, "waited for: {what}\n{:#?}", self.log.lock().unwrap().iter().filter(|e| e.0 != "laser-status" && e.0 != "laser-progress").collect::<Vec<_>>());
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn job(&self, lines: &[&str]) {
        self.tx.send(Cmd::Job(lines.iter().map(|s| s.to_string()).collect())).unwrap();
    }
    fn done(&self) -> Vec<String> {
        self.laser.lock().unwrap().done.clone()
    }
    fn finish(self) -> Laser {
        self.tx.send(Cmd::Disconnect).unwrap();
        self.thread.join().unwrap();
        self.laser
    }
}

/// Two squares, with a rapid between them. As GRBL G-code, which the session turns into Marlin's.
const JOB: [&str; 14] =
    ["G21", "G90", "M4 S0", "G0X10Y10", "G1X50S128F4800", "Y50", "X10", "Y10", "G0X80Y80", "G1X120S200", "Y120", "X80", "M5", "M2"];
const HOWS: [&str; 3] = ["inline", "onOff", "fan"];

#[test]
fn a_job_runs_to_the_end_with_the_beam_only_on_the_cuts() {
    std::thread::scope(|s| {
        for how in HOWS {
            s.spawn(move || {
                let r = start(how, 1.0, |_| {});
                r.job(&JOB);
                r.wait("the job's end", |r| r.said("laser-console", "Job complete"));
                assert_eq!(r.state_after(), "Idle");
                let l = r.finish();
                let l = l.lock().unwrap();
                assert!((l.burned_mm - 280.0).abs() < 0.5, "{how}: {}", l.burned_mm);
                assert_eq!(l.rapid_burn_mm, 0.0, "{how}");
                assert!(l.still_burn_s < 0.05, "{how}: {} s still", l.still_burn_s);
                assert_eq!(l.beam(), 0.0, "{how}");
            });
        }
    });
}

impl Run {
    fn state_after(&self) -> String {
        std::thread::sleep(Duration::from_millis(400));
        self.state()
    }
}

#[test]
fn pause_turns_the_beam_off_and_carrying_on_finishes_the_job() {
    std::thread::scope(|s| {
        for how in HOWS {
            s.spawn(move || {
                let r = start(how, 1.0, |_| {});
                r.job(&JOB);
                r.wait("burning", |r| r.laser.lock().unwrap().burned_mm > 5.0);
                r.tx.send(Cmd::Realtime(b'!')).unwrap();
                r.wait("paused", |r| r.said("laser-console", "Paused, with the laser off"));
                r.wait("on hold", |r| r.state() == "Hold");
                let at = |r: &Run| { let l = r.laser.lock().unwrap(); (l.pos(), l.beam(), l.moving(), l.still_burn_s) };
                let before = at(&r);
                assert_eq!((before.1, before.2), (0.0, false), "{how}: off, and standing still");
                // a jog now would move the rest of the job
                r.tx.send(Cmd::Line("$J=G91 G21 X10 Y0 F3000".into())).unwrap();
                std::thread::sleep(Duration::from_millis(500));
                assert_eq!(at(&r), before, "{how}: it stays that way");
                r.tx.send(Cmd::Realtime(b'~')).unwrap();
                r.wait("the job's end", |r| r.said("laser-console", "Job complete"));
                let l = r.finish();
                let l = l.lock().unwrap();
                assert!((l.burned_mm - 280.0).abs() < 0.5, "{how}: every cut was made: {}", l.burned_mm);
                assert_eq!(l.rapid_burn_mm, 0.0, "{how}");
            });
        }
    });
}

#[test]
fn stop_drops_the_rest_with_the_beam_off() {
    std::thread::scope(|s| {
        for how in HOWS {
            for emergency in [true, false] {
                s.spawn(move || {
                    let r = start(how, 1.0, |m| m.emergency = emergency);
                    assert_eq!(r.said("laser-console", "without EMERGENCY_PARSER"), !emergency);
                    r.job(&JOB);
                    r.wait("burning", |r| r.laser.lock().unwrap().burned_mm > 3.0);
                    r.tx.send(Cmd::Stop).unwrap();
                    r.wait("stopped", |r| r.said("laser-console", "Stopped."));
                    r.wait("still", |r| !r.laser.lock().unwrap().moving());
                    r.wait("the app knows", |r| r.state() == "Idle");
                    let burned = r.laser.lock().unwrap().burned_mm;
                    std::thread::sleep(Duration::from_millis(300));
                    {
                        let l = r.laser.lock().unwrap();
                        assert_eq!((l.beam(), l.burned_mm), (0.0, burned), "{how}, {emergency}");
                        assert!(burned < 40.0, "{how}, {emergency}: {burned} mm");
                    }
                    assert!(!r.said("laser-console", "complete"));
                    // and it takes the next job, from where the head really is
                    r.job(&["G90", "M5", "G0 X5 Y5 F6000"]);
                    r.wait("the next job", |r| r.said("laser-console", "Job complete"));
                    assert_eq!(r.finish().lock().unwrap().pos()[..2], [5.0, 5.0]);
                });
            }
        }
    });
}

#[test]
fn disconnecting_in_a_job_stops_it() {
    let r = start("inline", 1.0, |_| {});
    r.job(&JOB);
    r.wait("burning", |r| r.laser.lock().unwrap().burned_mm > 3.0);
    let l = r.finish();
    let mut l = l.lock().unwrap();
    l.tick(1.0);
    assert!(!l.moving() && l.beam() == 0.0);
}

#[test]
fn answers_nobody_asked_for_dont_put_it_out_of_step() {
    let r = start("inline", 1.0, |m| m.chatter = Some(0.2));
    r.job(&JOB);
    r.wait("the job's end", |r| r.said("laser-console", "Job complete"));
    // done means done: the head is where the job ends
    assert_eq!(r.laser.lock().unwrap().pos()[..2], [80.0, 120.0]);
    assert!(!r.said("laser-console", "sys_staus"), "and the Console isn't filled with them");
    r.finish();
}

#[test]
fn moving_homing_and_framing_have_the_laser_off() {
    let r = start("inline", 5.0, |_| {});
    r.tx.send(Cmd::Line("$J=G91 G21 X30.000 Y20.000 F3000".into())).unwrap();
    r.wait("moving", |r| r.state() == "Jog");
    r.wait("there", |r| r.state() == "Idle");
    assert_eq!(r.laser.lock().unwrap().pos()[..2], [30.0, 20.0]);
    r.tx.send(Cmd::Frame(["G90", "M5", "G1 X10.000 Y10.000 F3000", "G1 X60.000 Y10.000 F3000", "G1 X10.000 Y10.000 F3000"].map(String::from).to_vec())).unwrap();
    r.wait("framed", |r| r.said("laser-console", "Frame complete"));
    r.tx.send(Cmd::Line("$H".into())).unwrap();
    r.wait("home", |r| r.done().iter().any(|l| l == "G28 X Y") && r.state() == "Idle");
    r.tx.send(Cmd::Line("$$".into())).unwrap();
    r.wait("told", |r| r.said("laser-console", "GRBL command"));
    let l = r.finish();
    let l = l.lock().unwrap();
    assert_eq!(l.burned_mm, 0.0);
    assert_eq!(l.pos()[..2], [0.0, 0.0]);
}

/// A laser that says these things and nothing else.
struct Says(Arc<Mutex<(Vec<u8>, String)>>);
impl Link for Says {
    fn describe(&self) -> String {
        "scripted".into()
    }
    fn write_all(&mut self, b: &[u8]) -> std::io::Result<()> {
        let mut s = self.0.lock().unwrap();
        s.0.extend_from_slice(b);
        // it answers what it is, and every mark
        for l in String::from_utf8_lossy(b).lines() {
            if l == "M115" {
                s.1 += "FIRMWARE_NAME:Marlin\nok\n";
            } else if l.starts_with("M118") {
                s.1 += &format!("echo:Unknown command: \"{l}\"\nok\n");
            } else if l == "M114" {
                s.1 += "X:0.00 Y:0.00 Z:0.00 E:0.00 Count X:0 Y:0 Z:0\nok\n";
            } else if l.starts_with("M3") {
                s.1 += &format!("echo:Unknown command: \"{l}\"\nok\n");
            } else if l.starts_with("G1") {
                s.1 += "Error:Printer halted. kill() called!\n";
            } else {
                s.1 += "ok\n";
            }
        }
        Ok(())
    }
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        std::thread::sleep(Duration::from_millis(1));
        let out = std::mem::take(&mut self.0.lock().unwrap().1);
        buf[..out.len()].copy_from_slice(out.as_bytes());
        Ok(out.len())
    }
}

#[test]
fn a_laser_that_doesnt_know_m3_or_halts_ends_the_job_and_says_why() {
    let app = tauri::test::mock_app();
    let log: Log = Default::default();
    for n in ["laser-alert", "laser-status"] {
        let l = log.clone();
        app.handle().listen_any(n, move |e| l.lock().unwrap().push((n.into(), e.payload().to_string())));
    }
    let wire = Arc::new(Mutex::new((vec![], String::new())));
    let (tx, rx) = channel();
    let (h, w) = (app.handle().clone(), Says(wire.clone()));
    let t = std::thread::spawn(move || run_marlin(h, Box::new(w), Machine::default(), rx));
    let wait = |what: &str| {
        let end = Instant::now() + Duration::from_secs(10);
        while !log.lock().unwrap().iter().any(|e| e.1.contains(what)) {
            assert!(Instant::now() < end, "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    wait("\"Idle\"");
    std::thread::sleep(Duration::from_millis(100));
    tx.send(Cmd::Job(JOB.map(String::from).to_vec())).unwrap();
    wait("doesn't know M3");
    assert!(!String::from_utf8_lossy(&wire.lock().unwrap().0).contains("G1"), "nothing after it was sent");
    std::thread::sleep(Duration::from_millis(200));
    tx.send(Cmd::Job(["G90", "G1 X5 F600", "G1 X9"].map(String::from).to_vec())).unwrap();
    wait("has halted");
    wait("\"Alarm\"");
    tx.send(Cmd::Disconnect).unwrap();
    t.join().unwrap();
}

#[test]
fn reads_where_the_head_is() {
    assert_eq!(position("X:10.50 Y:127.00 Z:-1.00 E:0.00 Count X: 0 Y:10160 Z:116000"), Some([10.5, 127.0, -1.0]));
    assert_eq!(position("ok"), None);
}
