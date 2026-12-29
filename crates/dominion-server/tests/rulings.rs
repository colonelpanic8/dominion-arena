//! Every ruling in `data/rulings` holds (docs/scenarios.md).

use dominion_server::scenario;
use std::path::Path;

#[test]
fn every_ruling_holds() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/rulings");
    let files = scenario::files(&dir).unwrap();
    assert!(!files.is_empty());
    let mut wrong = vec![];
    for path in files {
        match scenario::read(&path).and_then(|s| s.run()) {
            Ok(report) if report.result == scenario::Verdict::Passed => {}
            Ok(report) => wrong.push(format!("{}: {}", path.display(), report.text())),
            Err(e) => wrong.push(format!("{}: {e}", path.display())),
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}
