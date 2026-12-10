//! Offline Canvas input, explicit roster, and preview output ownership.
use std::path::Path;
use std::process::{Command, Output};

use calamine::{Data, Reader, Xlsx};
use scriptmark_core::models::TestStatus;
use scriptmark_core::record::{Record, Source};
use scriptmark_core::runner::sandbox::Isolation;
use serde_json::json;

fn write(root: &Path, name: &str, value: &str) {
	let path = root.join(name);
	std::fs::create_dir_all(path.parent().unwrap()).unwrap();
	std::fs::write(path, value).unwrap();
}

fn fixture() -> tempfile::TempDir {
	let dir = tempfile::tempdir().unwrap();
	let root = dir.path();
	write(
		root,
		"tests/test_echo.toml",
		include_str!("fixtures/setup-literals.toml"),
	);
	write(
		root,
		"tests/checks.py",
		include_str!("fixtures/setup-literals-checks.py"),
	);
	write(
		root,
		"bundle/attachments/7/echo.py",
		include_str!("fixtures/setup-literals-student.py"),
	);
	write(
		root,
		"bundle/canvas-payload.json",
		&json!({
			"course_id": 1, "assignment_id": 2,
			"users": [{"id": 11, "sis_user_id": "001", "name": "=Canvas Alice"}],
			"submissions": [{"user_id": 11, "attempt": 1, "workflow_state": "submitted",
				"attachments": [{"id": 7, "filename": "echo.py"}]}]
		})
		.to_string(),
	);
	write(
		root,
		"bundle/attachments.json",
		&json!({"7": {"stored": {
			"path": root.join("bundle/attachments/7/echo.py"), "size": 0
		}}})
		.to_string(),
	);
	write(
		root,
		"assignment.toml",
		"[assignment]\nname='Canvas input'\n[grading]\nscale=100\n",
	);
	write(
		root,
		"roster.csv",
		"name,class,student_id\nStale Name,1,001\nSupplied Bob,1,002\n",
	);
	dir
}

fn cli(root: &Path, args: &[&str]) -> Output {
	Command::new(env!("CARGO_BIN_EXE_scriptmark"))
		.current_dir(root)
		.args(args)
		.output()
		.unwrap()
}

fn success(root: &Path, args: &[&str]) {
	let output = cli(root, args);
	assert!(
		output.status.success(),
		"{}\n{}",
		String::from_utf8_lossy(&output.stdout),
		String::from_utf8_lossy(&output.stderr)
	);
}

#[test]
fn canvas_roster_survives_grade_replay_rescore_and_export() {
	let dir = fixture();
	// Relative CLI inputs use the child's working directory, which may resolve a
	// temporary-directory alias such as macOS /var to /private/var.
	let root = dir.path().canonicalize().unwrap();
	let root = root.as_path();
	success(
		root,
		&[
			"grade",
			"--canvas",
			"bundle",
			"-t",
			"tests",
			"--roster",
			"roster.csv",
			"-o",
			"fresh.json",
		],
	);
	let record = Record::load(&root.join("fresh.json")).unwrap();
	assert_eq!(record.format, 1);
	assert!(
		record.evidence.inputs.resolved.is_none(),
		"Canvas is not local-source provenance"
	);
	assert_eq!(
		record.evidence.inputs.source,
		Source::Canvas {
			bundle: root.join("bundle"),
			roster: Some(root.join("roster.csv")),
		}
	);
	assert_eq!(record.evidence.bundle.isolation, Some(Isolation::Sandboxed));
	let alice = record
		.evidence
		.students
		.iter()
		.find(|s| s.student_id == "001")
		.unwrap();
	assert_eq!(
		alice.student_name.as_deref(),
		Some("=Canvas Alice"),
		"enrollment outranks a stale supplied name"
	);
	assert!(
		record
			.evidence
			.students
			.iter()
			.any(|s| s.student_id == "002" && s.student_name.as_deref() == Some("Supplied Bob"))
	);
	let cases: Vec<_> = alice.test_results.iter().flat_map(|r| &r.cases).collect();
	assert_eq!(cases.len(), 8);
	for case in &cases {
		assert_eq!(case.status, TestStatus::Passed, "{case:?}");
	}
	let scalar = cases
		.iter()
		.find(|c| c.case_name == "setup scalar")
		.unwrap();
	assert_eq!(scalar.actual.as_deref(), Some("\"$literal\""));
	assert_eq!(scalar.expected.as_deref(), Some("\"$literal\""));
	let frozen_path = root.join(
		record
			.evidence
			.bundle
			.frozen
			.as_ref()
			.unwrap()
			.path
			.as_ref()
			.unwrap(),
	);
	let frozen = std::fs::read(&frozen_path).unwrap();
	assert_eq!(
		serde_json::from_slice::<serde_json::Value>(&frozen).unwrap()["format"],
		3
	);
	success(
		root,
		&[
			"grade",
			"--canvas",
			"bundle",
			"-t",
			"tests",
			"--roster",
			"roster.csv",
			"-o",
			"replay.json",
			"--replay",
			frozen_path.to_str().unwrap(),
		],
	);
	let replay = Record::load(&root.join("replay.json")).unwrap();
	let again = replay
		.evidence
		.students
		.iter()
		.find(|s| s.student_id == "001")
		.unwrap();
	for (a, b) in cases
		.iter()
		.zip(again.test_results.iter().flat_map(|r| &r.cases))
	{
		assert_eq!(a.actual, b.actual);
		assert_eq!(a.expected, b.expected);
		assert_eq!(b.status, TestStatus::Passed);
	}
	assert_eq!(std::fs::read(&frozen_path).unwrap(), frozen);
	success(root, &["export", "fresh.json", "-o", "grades.csv"]);
	success(root, &["export", "fresh.json", "-o", "grades.xlsx"]);
	let csv = std::fs::read_to_string(root.join("grades.csv")).unwrap();
	assert!(csv.contains("'=Canvas Alice"));
	let mut book: Xlsx<_> = calamine::open_workbook(root.join("grades.xlsx")).unwrap();
	assert!(
		book.worksheet_range("record")
			.unwrap()
			.rows()
			.any(|r| r.first() == Some(&Data::String("roster".into()))
				&& r.get(1) == Some(&Data::String(root.join("roster.csv").display().to_string())))
	);
	assert!(
		book.worksheet_range("grades")
			.unwrap()
			.rows()
			.any(|r| r.contains(&Data::String("=Canvas Alice".into())))
	);
	write(
		root,
		"assignment.toml",
		"[assignment]\nname='Canvas input'\n[grading]\nscale=50\n",
	);
	success(root, &["rescore", "fresh.json"]);
	let rescored = Record::load(&root.join("fresh.json")).unwrap();
	assert_eq!(rescored.digest, record.digest);
	assert_eq!(rescored.revisions.len(), 2);
	let before = std::fs::read(root.join("fresh.json")).unwrap();
	std::fs::remove_file(root.join("roster.csv")).unwrap();
	let error = cli(root, &["rescore", "fresh.json"]);
	assert!(
		!error.status.success(),
		"the saved explicit roster must be read again"
	);
	assert_eq!(std::fs::read(root.join("fresh.json")).unwrap(), before);
}

#[test]
fn canvas_refuses_a_missing_roster_and_local_input_configuration() {
	let dir = fixture();
	let root = dir.path();
	let error = cli(
		root,
		&[
			"match",
			"--canvas",
			"bundle",
			"-t",
			"tests",
			"--roster",
			"missing.csv",
			"-o",
			"preview.json",
		],
	);
	assert!(!error.status.success());
	assert!(String::from_utf8_lossy(&error.stderr).contains("missing.csv"));
	assert!(!root.join("preview.json").exists());
	write(
		root,
		"assignment.toml",
		"[assignment]\nname='Canvas input'\n[input.roster]\npath='roster.csv'\n",
	);
	let error = cli(
		root,
		&[
			"match",
			"--canvas",
			"bundle",
			"-t",
			"tests",
			"-o",
			"preview.json",
		],
	);
	assert!(!error.status.success());
	assert!(String::from_utf8_lossy(&error.stderr).contains("also configures [input]"));
}

#[test]
fn preview_never_overwrites_the_bundle_even_with_force() {
	let dir = fixture();
	let root = dir.path();
	write(root, "bundle/input.json", "{\"receipt\":\"keep\"}\n");
	for name in [
		"bundle/input.json",
		"bundle/canvas-payload.json",
		"bundle/attachments.json",
		"bundle/attachments/7/echo.py",
	] {
		let before = std::fs::read(root.join(name)).unwrap();
		let result = cli(
			root,
			&[
				"match", "--canvas", "bundle", "-t", "tests", "-o", name, "--force",
			],
		);
		assert!(!result.status.success());
		assert!(String::from_utf8_lossy(&result.stderr).contains("outside the Canvas bundle"));
		assert_eq!(std::fs::read(root.join(name)).unwrap(), before);
	}
	success(
		root,
		&[
			"match",
			"--canvas",
			"bundle",
			"-t",
			"tests",
			"-o",
			"preview.json",
		],
	);
	assert_eq!(
		std::fs::read_to_string(root.join("bundle/input.json")).unwrap(),
		"{\"receipt\":\"keep\"}\n"
	);
}

#[test]
fn grade_refuses_an_outside_attachment_before_writing_a_record_or_receipt() {
	let dir = fixture();
	let root = dir.path();
	write(root, "outside.py", "def echo(x): return x\n");
	write(
		root,
		"bundle/attachments.json",
		&json!({"7":{"stored":{
			"path": root.join("outside.py"), "size":0
		}}})
		.to_string(),
	);
	let result = cli(
		root,
		&[
			"grade",
			"--canvas",
			"bundle",
			"-t",
			"tests",
			"-o",
			"record.json",
		],
	);
	assert!(!result.status.success());
	assert!(String::from_utf8_lossy(&result.stderr).contains("outside the Canvas bundle"));
	assert!(!root.join("record.json").exists());
	assert!(!root.join("bundle/input.json").exists());
}
