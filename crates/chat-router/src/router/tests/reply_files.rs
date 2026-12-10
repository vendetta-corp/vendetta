//! A final reply's linked documents on a chat service: sent as files after
//! its text; its videos stay links there.
use super::*;

#[test]
fn a_reply_sends_its_linked_documents_after_its_text() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let pdf = directory.path().join("Intro-Meeting-Plan.pdf");
    fs::write(&pdf, b"%PDF-1.7 plan").unwrap();
    let fake = directory.path().join("page.pdf");
    fs::write(&fake, b"<html>").unwrap();
    let clip = directory.path().join("clip.mp4");
    fs::write(&clip, b"not read").unwrap();
    let text = format!(
        "Done: [Meeting plan]({}), [page]({}), [clip]({}), [rel](plan.pdf).",
        pdf.display(),
        fake.display(),
        clip.display()
    );
    {
        let mut h = harness.lock();
        h.takes_files = true;
        h.batches.insert(
            Some("baseline".into()),
            batch("finished", &[("final", text.as_str())], false),
        );
    }
    router.tick().unwrap();
    let h = harness.lock();
    assert_eq!(
        h.sent_files,
        [(
            "Intro-Meeting-Plan.pdf".to_owned(),
            b"%PDF-1.7 plan".to_vec(),
            "Meeting plan".to_owned()
        )]
    );
    drop(h);
    // The file that is not what its name says is told beside the reply.
    let texts = sent_texts(&harness);
    assert!(
        texts.iter().any(|text| text
            == "File page.pdf was not attached: its contents are not what its name says."),
        "{texts:?}"
    );
    assert!(!texts.iter().any(|text| text.contains("clip.mp4 was")));
    // Delivered once.
    router.tick().unwrap();
    assert_eq!(harness.lock().sent_files.len(), 1);
}

#[test]
fn without_files_a_reply_stays_text() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let pdf = directory.path().join("plan.pdf");
    fs::write(&pdf, b"%PDF-1.7 plan").unwrap();
    let text = format!("[plan]({})", pdf.display());
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("finished", &[("final", text.as_str())], false),
    );
    router.tick().unwrap();
    assert!(harness.lock().sent_files.is_empty());
}
