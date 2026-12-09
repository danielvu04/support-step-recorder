//! Redaction: a screenshot region blacked out in the image data, and typed
//! text replaced, leave nothing of the original in the saved or exported guide.

mod common;

use std::fs;
use std::path::PathBuf;

use common::*;
use ssr_core::assets::sha256_hex;
use ssr_core::editor::{EditError, EditKind, EditorDocument, REDACTED};
use ssr_core::import::ImportLimits;
use ssr_core::model::WindowInfo;
use ssr_core::project;
use ssr_core::redact::{Region, BLACK};
use ssr_core::session::Session;
use ssr_core::text::KeyToken;
use ssr_core::{export, Action, Button, Lang, Progress};
use uuid::Uuid;

const W: u32 = 64;
const H: u32 = 40;
/// The area blacked out in most tests.
const AREA: Region = Region {
    x: 8,
    y: 6,
    w: 20,
    h: 10,
};

fn decode(bytes: &[u8]) -> image::RgbaImage {
    image::load_from_memory(bytes).unwrap().to_rgba8()
}

fn inside(r: Region, x: u32, y: u32) -> bool {
    x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
}

/// A guide of two steps showing the SAME original image (one asset, shared).
struct Shared {
    doc: EditorDocument,
    orig_ref: String,
    orig: Vec<u8>,
    a: Uuid,
    b: Uuid,
}

fn shared_guide(scratch: &Scratch) -> Shared {
    let mut doc = new_doc(scratch);
    let orig = webp(W, H, [200, 30, 30]);
    let (orig_ref, _) = doc
        .assets()
        .put(&orig, ssr_core::assets::ImageKind::Webp)
        .unwrap();
    let a = doc
        .add_manual_step(0, "Step A", Some(orig_ref.clone()))
        .unwrap();
    let b = doc
        .add_manual_step(1, "Step B", Some(orig_ref.clone()))
        .unwrap();
    Shared {
        doc,
        orig_ref,
        orig,
        a,
        b,
    }
}

/// A guide whose only screenshot is used by one step.
fn single_guide(scratch: &Scratch) -> Shared {
    let mut s = shared_guide(scratch);
    s.doc.delete_step(s.b).unwrap();
    s
}

struct Out {
    zip: PathBuf,
    html: PathBuf,
    proj: PathBuf,
}

fn export_all(doc: &EditorDocument, scratch: &Scratch, tag: &str) -> Out {
    let snap = doc.snapshot();
    let out = Out {
        zip: scratch.path(&format!("{tag}.zip")),
        html: scratch.path(&format!("{tag}.html")),
        proj: scratch.path(&format!("{tag}.ssrproj")),
    };
    export::export_guide(&snap, &out.zip, &Progress::new(), Lang::En).unwrap();
    export::export_guide_html(&snap, &out.html, &Progress::new(), Lang::En).unwrap();
    project::save_project(&snap, &out.proj).unwrap();
    out
}

fn members(path: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    zip_names(path)
        .into_iter()
        .map(|n| {
            let data = zip_member(path, &n);
            (n, data)
        })
        .collect()
}

/// Data URIs of a single-file HTML, decoded.
fn html_images(html: &str) -> Vec<Vec<u8>> {
    img_srcs(html)
        .iter()
        .map(|s| unbase64(s.split_once("base64,").unwrap().1))
        .collect()
}

/// How many copies of `bytes` are in the ZIP, the single HTML, the project.
fn copies(out: &Out, bytes: &[u8]) -> (usize, usize, usize) {
    let in_members = |p: &std::path::Path| members(p).iter().filter(|(_, d)| d == bytes).count();
    let html = fs::read_to_string(&out.html).unwrap();
    (
        in_members(&out.zip),
        html_images(&html).iter().filter(|d| *d == bytes).count(),
        in_members(&out.proj),
    )
}

/// Whether `needle` appears in a member name or text, in the single HTML.
fn mentions(out: &Out, needle: &str) -> bool {
    let in_archive = |p: &std::path::Path| {
        members(p)
            .iter()
            .any(|(n, d)| n.contains(needle) || String::from_utf8_lossy(d).contains(needle))
    };
    in_archive(&out.zip)
        || in_archive(&out.proj)
        || fs::read_to_string(&out.html).unwrap().contains(needle)
}

fn assert_black_in(img: &image::RgbaImage, area: Region, original: &image::RgbaImage) {
    assert_eq!(img.dimensions(), original.dimensions());
    for (x, y, px) in img.enumerate_pixels() {
        if inside(area, x, y) {
            assert_eq!(*px, BLACK, "({x},{y}) must be black");
        } else {
            assert_eq!(px, original.get_pixel(x, y), "({x},{y}) must be unchanged");
        }
    }
}

/// Only the redacted step changes: the other one still shows the original.
#[test]
fn redaction_does_not_touch_other_steps_sharing_the_asset() {
    let scratch = Scratch::new("red-shared");
    let mut s = shared_guide(&scratch);
    assert_eq!(s.doc.steps()[0].screenshot, s.doc.steps()[1].screenshot);

    s.doc.redact_image(s.a, &[AREA]).unwrap();

    let a = s.doc.step(s.a).unwrap().screenshot.clone().unwrap();
    let b = s.doc.step(s.b).unwrap().screenshot.clone().unwrap();
    assert_ne!(a, s.orig_ref, "the redacted step has a new asset");
    assert_eq!(b, s.orig_ref, "the other step keeps the original");
    assert_eq!(s.doc.assets().read(&b).unwrap(), s.orig, "bytes intact");
    let path = s.doc.assets().path_of(&s.orig_ref).unwrap();
    assert_eq!(sha(&path), sha256_hex(&s.orig), "file untouched on disk");
    // The new asset is content-addressed: its name is its hash.
    let new_bytes = s.doc.assets().read(&a).unwrap();
    assert!(a.contains(&sha256_hex(&new_bytes)));
    assert_black_in(&decode(&new_bytes), AREA, &decode(&s.orig));
    s.doc.close();
}

/// Undo goes back to the original image, redo to the redacted one.
#[test]
fn undo_restores_the_original_and_redo_the_redaction() {
    let scratch = Scratch::new("red-undo");
    let mut s = shared_guide(&scratch);
    s.doc.redact_image(s.a, &[AREA]).unwrap();
    let redacted = s.doc.step(s.a).unwrap().screenshot.clone().unwrap();
    assert_eq!(s.doc.can_undo(), Some(EditKind::RedactImage));

    assert_eq!(s.doc.undo().unwrap(), EditKind::RedactImage);
    let back = s.doc.step(s.a).unwrap().screenshot.clone().unwrap();
    assert_eq!(back, s.orig_ref);
    assert_eq!(s.doc.assets().read(&back).unwrap(), s.orig);
    assert_eq!(s.doc.can_redo(), Some(EditKind::RedactImage));

    assert_eq!(s.doc.redo().unwrap(), EditKind::RedactImage);
    assert_eq!(s.doc.step(s.a).unwrap().screenshot, Some(redacted));
    s.doc.close();
}

/// Several regions in one call are one undo step; successive calls stack.
#[test]
fn several_regions_and_successive_redactions_stack() {
    let scratch = Scratch::new("red-stack");
    let mut s = single_guide(&scratch);
    let original = decode(&s.orig);
    let (r1, r2, r3) = (
        AREA,
        Region::new(40, 20, 10, 10),
        Region::new(0, 30, 64, 10),
    );

    s.doc.redact_image(s.a, &[r1, r2]).unwrap();
    let after_two = s.doc.step(s.a).unwrap().screenshot.clone().unwrap();
    s.doc.redact_image(s.a, &[r3]).unwrap();
    let after_three = s.doc.step(s.a).unwrap().screenshot.clone().unwrap();
    let img = decode(&s.doc.assets().read(&after_three).unwrap());
    for (x, y, px) in img.enumerate_pixels() {
        if [r1, r2, r3].iter().any(|r| inside(*r, x, y)) {
            assert_eq!(*px, BLACK, "({x},{y})");
        } else {
            assert_eq!(px, original.get_pixel(x, y), "({x},{y})");
        }
    }

    // One undo per call, not per region.
    s.doc.undo().unwrap();
    assert_eq!(s.doc.step(s.a).unwrap().screenshot, Some(after_two));
    s.doc.undo().unwrap();
    assert_eq!(
        s.doc.step(s.a).unwrap().screenshot,
        Some(s.orig_ref.clone())
    );
    assert_eq!(
        s.doc.can_undo(),
        Some(EditKind::Delete),
        "no redaction left"
    );
    s.doc.close();
}

#[test]
fn refused_redactions_change_nothing() {
    let scratch = Scratch::new("red-errors");
    let mut s = single_guide(&scratch);
    let blank = s.doc.add_manual_step(1, "No image", None).unwrap();
    let revision = s.doc.revision();

    assert!(matches!(
        s.doc.redact_image(Uuid::new_v4(), &[AREA]),
        Err(EditError::UnknownStep(_))
    ));
    assert_eq!(
        s.doc.redact_image(blank, &[AREA]),
        Err(EditError::NoScreenshot(blank))
    );
    assert_eq!(
        s.doc.redact_image(s.a, &[Region::new(500, 500, 10, 10)]),
        Err(EditError::OutsideImage)
    );
    assert_eq!(
        s.doc.redact_image(s.a, &[Region::new(5, 5, 0, 9)]),
        Err(EditError::OutsideImage)
    );
    assert_eq!(s.doc.redact_image(s.a, &[]), Err(EditError::OutsideImage));
    assert_eq!(s.doc.revision(), revision, "no edit was recorded");
    assert_eq!(
        s.doc.step(s.a).unwrap().screenshot,
        Some(s.orig_ref.clone())
    );

    // The same area again gives the same pixels: nothing to do, no history.
    s.doc.redact_image(s.a, &[AREA]).unwrap();
    let revision = s.doc.revision();
    assert_eq!(s.doc.redact_image(s.a, &[AREA]), Err(EditError::NoChange));
    assert_eq!(s.doc.revision(), revision);
    s.doc.close();
}

/// The core requirement: the original is in none of the three outputs.
#[test]
fn the_original_is_absent_from_the_html_the_zip_and_the_project() {
    let scratch = Scratch::new("red-export");
    let mut s = single_guide(&scratch);
    let original = decode(&s.orig);
    let orig_hash = sha256_hex(&s.orig);

    // Control: before the redaction the original IS in every output, so the
    // checks below cannot pass by looking at the wrong thing.
    let before = export_all(&s.doc, &scratch, "before");
    assert_eq!(copies(&before, &s.orig), (1, 1, 1));
    assert!(mentions(&before, &orig_hash));

    s.doc.redact_image(s.a, &[AREA]).unwrap();
    let redacted_ref = s.doc.step(s.a).unwrap().screenshot.clone().unwrap();
    let redacted = s.doc.assets().read(&redacted_ref).unwrap();
    let out = export_all(&s.doc, &scratch, "after");

    assert_eq!(copies(&out, &s.orig), (0, 0, 0), "original bytes");
    assert!(!mentions(&out, &orig_hash), "original hash or file name");
    assert!(!mentions(&out, &s.orig_ref), "original reference");
    // What is exported instead is the redacted image, black where asked.
    assert_eq!(copies(&out, &redacted), (1, 1, 1));
    for name in [&out.zip, &out.proj] {
        let img = zip_member(name, &redacted_ref);
        assert_black_in(&decode(&img), AREA, &original);
    }
    let html = fs::read_to_string(&out.html).unwrap();
    assert_black_in(&decode(&html_images(&html)[0]), AREA, &original);

    // A saved project reopens with the redacted image, in another workspace.
    let ws = workspace(&scratch);
    let (reopened, warnings) =
        EditorDocument::open_project(&out.proj, ws, &ImportLimits::default())
            .map_err(|e| e.0)
            .unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let r = reopened.steps()[0].screenshot.clone().unwrap();
    assert_black_in(
        &decode(&reopened.assets().read(&r).unwrap()),
        AREA,
        &original,
    );
    reopened.close();
    s.doc.close();
}

/// An image only reachable through undo/redo is not exported, and a step
/// still using the original keeps it (the redaction is per step).
#[test]
fn only_what_the_current_steps_reference_is_exported() {
    let scratch = Scratch::new("red-orphan");
    let mut s = shared_guide(&scratch);
    let orig_hash = sha256_hex(&s.orig);

    s.doc.redact_image(s.a, &[AREA]).unwrap();
    let redacted_ref = s.doc.step(s.a).unwrap().screenshot.clone().unwrap();
    let redacted = s.doc.assets().read(&redacted_ref).unwrap();

    // Step B still shows the original: it is exported, once, and so is the
    // redacted image of step A.
    let shared = export_all(&s.doc, &scratch, "shared");
    assert_eq!(copies(&shared, &s.orig), (1, 1, 1));
    assert_eq!(copies(&shared, &redacted), (1, 1, 1));

    // Redact B as well: the original is now referenced by nobody.
    s.doc.redact_image(s.b, &[AREA]).unwrap();
    let both = export_all(&s.doc, &scratch, "both");
    assert_eq!(copies(&both, &s.orig), (0, 0, 0));
    assert!(!mentions(&both, &orig_hash));
    // A and B now point at the same redacted asset: stored once.
    assert_eq!(s.doc.steps()[0].screenshot, s.doc.steps()[1].screenshot);
    assert_eq!(copies(&both, &redacted), (1, 2, 1));

    // After undo the original is referenced again, so it comes back; after
    // redo it is gone again. The workspace file never decides.
    s.doc.undo().unwrap();
    assert_eq!(
        copies(&export_all(&s.doc, &scratch, "undone"), &s.orig),
        (1, 1, 1)
    );
    s.doc.redo().unwrap();
    assert_eq!(
        copies(&export_all(&s.doc, &scratch, "redone"), &s.orig),
        (0, 0, 0)
    );
    s.doc.close();
}

/// What stays on disk while the guide is open, and what does not.
#[test]
fn workspace_residue_until_the_guide_is_closed() {
    let scratch = Scratch::new("red-ws");
    let mut s = single_guide(&scratch);
    let ws_dir = s.doc.workspace_dir().to_path_buf();
    let recovery = ws_dir.join("recovery.json");
    let read_recovery = || fs::read_to_string(&recovery).unwrap();

    s.doc.write_recovery().unwrap();
    assert!(read_recovery().contains(&s.orig_ref), "control");

    s.doc.redact_image(s.a, &[AREA]).unwrap();
    let new_ref = s.doc.step(s.a).unwrap().screenshot.clone().unwrap();
    // Undo needs the original: it stays in the workspace, next to the new one.
    assert!(
        ws_dir.join(&s.orig_ref).is_file(),
        "original stays for undo"
    );
    assert!(ws_dir.join(&new_ref).is_file());
    let in_assets = fs::read_dir(ws_dir.join("assets")).unwrap().count();
    assert_eq!(in_assets, 2);
    // The recovery copy holds step records, never pixels; once written after
    // the edit it no longer names the original.
    s.doc.write_recovery().unwrap();
    let rec = read_recovery();
    assert!(!rec.contains(&s.orig_ref));
    assert!(rec.contains(&new_ref));
    // Undo, then the recovery copy names the original again.
    s.doc.undo().unwrap();
    s.doc.write_recovery().unwrap();
    assert!(read_recovery().contains(&s.orig_ref));
    s.doc.redo().unwrap();

    // Closing the guide removes the workspace: original, redacted, recovery.
    s.doc.close();
    assert!(!ws_dir.exists());
}

/// A stopped recording with a typed secret, the way the editor gets it.
fn typed_secret_guide(scratch: &Scratch, secret: &str) -> (EditorDocument, Uuid) {
    let ws = workspace(scratch);
    let capture = ws.subdir("capture").unwrap();
    let mut session = Session::new(&capture, Lang::En).unwrap();
    for c in secret.chars() {
        session.apply_key(KeyToken::Insert(c.to_string()));
    }
    let w = WindowInfo {
        title: "Login".into(),
        ..Default::default()
    };
    session.record_click(Button::Left, None, Some(w), None);
    session.stop();
    let doc = EditorDocument::from_session(&session, ws, "Login guide", Lang::En).unwrap();
    let id = doc
        .steps()
        .iter()
        .find(|s| matches!(&s.action, Action::Text { .. }))
        .and_then(|s| s.id)
        .expect("a typing step");
    (doc, id)
}

fn all_text_of(out: &Out) -> Vec<(String, String)> {
    let mut v = Vec::new();
    for (label, path) in [("zip", &out.zip), ("project", &out.proj)] {
        for (name, data) in members(path) {
            if !name.starts_with("assets/") {
                v.push((
                    format!("{label}:{name}"),
                    String::from_utf8_lossy(&data).into_owned(),
                ));
            }
        }
    }
    v.push(("single.html".into(), fs::read_to_string(&out.html).unwrap()));
    v
}

/// "Redact typed text" really removes the text from steps.json, project.json,
/// both HTML reports and the recovery copy.
#[test]
fn redacting_typed_text_removes_it_from_every_output() {
    let secret = "hunter2-S3CRET";
    let scratch = Scratch::new("red-text");
    let (mut doc, id) = typed_secret_guide(&scratch, secret);

    // Control: the secret is in every output before the redaction.
    let out = export_all(&doc, &scratch, "before");
    doc.write_recovery().unwrap();
    let recovery = doc.workspace_dir().join("recovery.json");
    let texts = all_text_of(&out);
    for (label, text) in &texts {
        if label.ends_with("steps.json") || label.ends_with("report.html") || label == "single.html"
        {
            assert!(text.contains(secret), "control: {label}");
        }
    }
    assert!(fs::read_to_string(&recovery).unwrap().contains(secret));

    doc.redact_text(id).unwrap();
    let out = export_all(&doc, &scratch, "after");
    doc.write_recovery().unwrap();
    let texts = all_text_of(&out);
    let names: Vec<&str> = texts.iter().map(|(l, _)| l.as_str()).collect();
    for expected in [
        "zip:steps.json",
        "zip:report.html",
        "project:project.json",
        "project:steps.json",
        "single.html",
    ] {
        assert!(names.contains(&expected), "{expected} in {names:?}");
    }
    for (label, text) in &texts {
        assert!(!text.contains(secret), "{label} still has the secret");
    }
    assert!(!fs::read_to_string(&recovery).unwrap().contains(secret));
    assert!(texts
        .iter()
        .any(|(l, t)| l == "zip:steps.json" && t.contains(REDACTED)));
    doc.close();
}

/// What typed-text redaction does not do: text the user wrote into the title
/// or the instructions is theirs and is left alone.
#[test]
fn redacting_typed_text_does_not_rewrite_the_users_own_title_or_notes() {
    let secret = "hunter2-S3CRET";
    let scratch = Scratch::new("red-text-own");
    let (mut doc, id) = typed_secret_guide(&scratch, secret);
    doc.set_title(id, Some(format!("Type {secret}"))).unwrap();
    doc.set_notes(id, format!("The password is {secret}"))
        .unwrap();
    doc.redact_text(id).unwrap();

    let out = export_all(&doc, &scratch, "own");
    let html = fs::read_to_string(&out.html).unwrap();
    assert!(html.contains(secret), "user-written text is kept as is");
    // The typed action itself is gone.
    let step = doc.step(id).unwrap();
    assert!(matches!(&step.action, Action::Text { content } if content == REDACTED));
    assert!(!step.description.contains(secret));
    doc.close();
}

// ── Click marker on a screenshot added by hand ──────────────────────────

const RING: image::Rgba<u8> = image::Rgba([235, 30, 30, 255]);

/// Pixels that differ between two images of the same size.
fn changed(a: &image::RgbaImage, b: &image::RgbaImage) -> Vec<(u32, u32)> {
    assert_eq!(a.dimensions(), b.dimensions());
    a.enumerate_pixels()
        .filter(|(x, y, p)| *p != b.get_pixel(*x, *y))
        .map(|(x, y, _)| (x, y))
        .collect()
}

/// The ring is drawn around the point, the point itself is left alone, and
/// every changed pixel is a ring pixel. The original asset stays intact and
/// the other step sharing it keeps the original.
#[test]
fn the_click_marker_is_a_ring_around_the_point_and_leaves_the_original() {
    let scratch = Scratch::new("mark-ring");
    let mut s = shared_guide(&scratch);
    let original = decode(&s.orig);

    s.doc.add_click_marker(s.a, 32, 20).unwrap();

    let a = s.doc.step(s.a).unwrap().screenshot.clone().unwrap();
    let b = s.doc.step(s.b).unwrap().screenshot.clone().unwrap();
    assert_ne!(a, s.orig_ref, "the marked step has a new asset");
    assert_eq!(b, s.orig_ref, "the other step keeps the original");
    assert_eq!(s.doc.assets().read(&b).unwrap(), s.orig, "bytes intact");

    let marked = decode(&s.doc.assets().read(&a).unwrap());
    let diff = changed(&marked, &original);
    assert!(!diff.is_empty(), "something was drawn");
    for (x, y) in &diff {
        assert_eq!(marked.get_pixel(*x, *y), &RING, "({x},{y}) is a ring pixel");
    }
    assert_eq!(
        marked.get_pixel(32, 20),
        original.get_pixel(32, 20),
        "the clicked point is not covered"
    );
    // The ring is on the 16 px circle, 64 px wide image: radius 16.
    assert_eq!(marked.get_pixel(32 + 16, 20), &RING);
    assert_eq!(marked.get_pixel(32 - 16, 20), &RING);
    assert_eq!(marked.get_pixel(32, 20 + 16), &RING);
    s.doc.close();
}

/// The same ring the recorder draws on a captured step.
#[test]
fn the_click_marker_matches_the_recorders_ring() {
    let scratch = Scratch::new("mark-same");
    let mut s = single_guide(&scratch);
    let mut expected = decode(&s.orig);
    ssr_core::capture::draw_click_marker(&mut expected, 30, 18);

    s.doc.add_click_marker(s.a, 30, 18).unwrap();

    let a = s.doc.step(s.a).unwrap().screenshot.clone().unwrap();
    let marked = decode(&s.doc.assets().read(&a).unwrap());
    assert_eq!(marked, expected);
    s.doc.close();
}

/// A point on the very edge is allowed; the ring is clipped, not refused.
#[test]
fn the_click_marker_at_a_corner_is_clipped() {
    let scratch = Scratch::new("mark-corner");
    let mut s = single_guide(&scratch);
    s.doc.add_click_marker(s.a, 0, 0).unwrap();
    s.doc.add_click_marker(s.a, W - 1, H - 1).unwrap();
    let a = s.doc.step(s.a).unwrap().screenshot.clone().unwrap();
    let marked = decode(&s.doc.assets().read(&a).unwrap());
    assert_eq!(marked.dimensions(), (W, H));
    assert_eq!(marked.get_pixel(16, 0), &RING);
    s.doc.close();
}

/// One undo entry per marker; undo gives the original, redo the marked image.
#[test]
fn undo_removes_the_click_marker_and_redo_brings_it_back() {
    let scratch = Scratch::new("mark-undo");
    let mut s = shared_guide(&scratch);
    s.doc.add_click_marker(s.a, 32, 20).unwrap();
    let marked = s.doc.step(s.a).unwrap().screenshot.clone().unwrap();
    assert_eq!(s.doc.can_undo(), Some(EditKind::ClickMarker));

    assert_eq!(s.doc.undo().unwrap(), EditKind::ClickMarker);
    assert_eq!(
        s.doc.step(s.a).unwrap().screenshot,
        Some(s.orig_ref.clone())
    );
    assert_eq!(s.doc.can_redo(), Some(EditKind::ClickMarker));

    assert_eq!(s.doc.redo().unwrap(), EditKind::ClickMarker);
    assert_eq!(s.doc.step(s.a).unwrap().screenshot, Some(marked));
    s.doc.close();
}

#[test]
fn refused_click_markers_change_nothing() {
    let scratch = Scratch::new("mark-errors");
    let mut s = single_guide(&scratch);
    let blank = s.doc.add_manual_step(1, "No image", None).unwrap();
    let revision = s.doc.revision();

    assert!(matches!(
        s.doc.add_click_marker(Uuid::new_v4(), 5, 5),
        Err(EditError::UnknownStep(_))
    ));
    assert_eq!(
        s.doc.add_click_marker(blank, 5, 5),
        Err(EditError::NoScreenshot(blank))
    );
    assert_eq!(
        s.doc.add_click_marker(s.a, W, 5),
        Err(EditError::OutsideImage)
    );
    assert_eq!(
        s.doc.add_click_marker(s.a, 5, H),
        Err(EditError::OutsideImage)
    );
    assert_eq!(s.doc.revision(), revision, "no edit was recorded");
    assert_eq!(
        s.doc.step(s.a).unwrap().screenshot,
        Some(s.orig_ref.clone())
    );

    // The same point again draws the same pixels: nothing to do.
    s.doc.add_click_marker(s.a, 32, 20).unwrap();
    let revision = s.doc.revision();
    assert_eq!(
        s.doc.add_click_marker(s.a, 32, 20),
        Err(EditError::NoChange)
    );
    assert_eq!(s.doc.revision(), revision);
    s.doc.close();
}

/// The marked image is exported and saved; the unmarked original is not.
#[test]
fn the_marked_image_replaces_the_original_in_every_output() {
    let scratch = Scratch::new("mark-export");
    let mut s = single_guide(&scratch);

    s.doc.add_click_marker(s.a, 32, 20).unwrap();
    let marked_ref = s.doc.step(s.a).unwrap().screenshot.clone().unwrap();
    let marked = s.doc.assets().read(&marked_ref).unwrap();
    let out = export_all(&s.doc, &scratch, "marked");

    assert_eq!(copies(&out, &s.orig), (0, 0, 0), "unmarked original");
    assert_eq!(copies(&out, &marked), (1, 1, 1), "marked image");
    s.doc.close();
}
