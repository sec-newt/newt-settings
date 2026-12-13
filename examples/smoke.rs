//! Makes a few edits to a copy of a real config and prints the diffs.
//! Usage: cargo run --example smoke -- /path/to/copy/config.kdl
use newt_settings::wmconfig::{Config, Value};
fn main() {
    let path = std::path::PathBuf::from(std::env::args().nth(1).expect("config path"));
    let mut c = Config::load(&path).unwrap();
    let edits: Vec<(&[&str], Option<Value>)> = vec![
        (&["focus-highlight", "width"], Some(Value::Int(6))),
        (&["speech", "announce-minimize"], Some(Value::Bool(false))),
        (&["zoom", "step"], Some(Value::Float(0.5))),
        (&["screen-filter", "crt", "glow"], Some(Value::Float(0.3))),
        (&["focus-highlight", "only-when-zoomed"], None),
    ];
    for (p, v) in edits {
        let plan = match v {
            Some(v) => c.plan_set(p, &v).unwrap(),
            None => c.plan_flag(p, true).unwrap(),
        };
        let files: Vec<_> = plan.iter().map(|(f, _)| c.file_name(*f)).collect();
        match c.apply(plan) {
            Ok(()) => println!("ok   {:?} -> {:?}", p, files),
            Err(e) => println!("FAIL {:?}: {e}", p),
        }
    }
}
