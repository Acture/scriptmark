//! The command line around frozen inputs (P-675): `grade` and `run` write them beside the
//! results, refuse to replace other inputs unless told to, and replay them on request.

use std::path::Path;
use std::process::{Command, Output};

use scriptmark_core::runner::frozen::Frozen;
use scriptmark_core::runner::generation::SeedSource;

const SPEC: &str = r#"
[meta]
name = "clamp"
file = "clamp.py"
function = "clamp"
language = "python"

[[cases]]
name = "clamp"
[cases.parametrize.args]
value = "int(-100, 100)"
low = "int(-49, -26)"
high = "int(26, 49)"
[cases.parametrize]
samples = [[-30, -30, 30]]
[cases.parametrize.random]
count = 4
seed = "random"
[cases.parametrize.oracle]
rhai = "if value < low { low } else if value > high { high } else { value }"
"#;

/// A bench with one template drawing a random seed, and one correct student.
fn bench() -> tempfile::TempDir {
	let dir = tempfile::tempdir().unwrap();
	let write = |name: &str, content: &str| {
		let path = dir.path().join(name);
		std::fs::create_dir_all(path.parent().unwrap()).unwrap();
		std::fs::write(path, content).unwrap();
	};
	write("tests/test_clamp.toml", SPEC);
	write(
		"submissions/alice_clamp.py",
		"def clamp(value, low, high):\n    return max(low, min(value, high))\n",
	);
	dir
}

fn scriptmark(dir: &Path, args: &[&str]) -> Output {
	Command::new(env!("CARGO_BIN_EXE_scriptmark"))
		.current_dir(dir)
		.args(args)
		.output()
		.unwrap()
}

fn stderr(output: &Output) -> String {
	String::from_utf8_lossy(&output.stderr).into_owned()
}

fn frozen(dir: &Path) -> Frozen {
	Frozen::load(&dir.join("out/results.cases.json")).unwrap_or_else(|e| panic!("{e}"))
}

const GRADE: [&str; 5] = ["grade", "submissions", "-t", "tests", "-o"];

#[test]
fn test_reference_preparation_failure_publishes_nothing_and_preserves_prior_results() {
	let temp: tempfile::TempDir = bench();
	let dir: &Path = temp.path();
	let spec: String = SPEC
		.replace(
			"rhai = \"if value < low { low } else if value > high { high } else { value }\"",
			"reference = \"reference.py\"\nfunction = \"answer\"",
		)
		.replace("seed = \"random\"", "seed = 42");
	std::fs::write(dir.join("tests/test_clamp.toml"), spec).unwrap();
	let reference: std::path::PathBuf = dir.join("tests/reference.py");
	std::fs::write(
		&reference,
		"def answer(value, low, high):\n    return max(low, min(value, high))\n",
	)
	.unwrap();
	let first: Output = scriptmark(
		dir,
		&[
			"grade",
			"submissions",
			"-t",
			"tests",
			"-o",
			"out/results.json",
		],
	);
	assert!(first.status.success(), "{}", stderr(&first));
	let results: Vec<u8> = std::fs::read(dir.join("out/results.json")).unwrap();
	let frozen_before: Frozen = frozen(dir);
	std::fs::write(
		&reference,
		"def answer(value, low, high):\n    raise RuntimeError('broken reference')\n",
	)
	.unwrap();
	for output in ["out/results.json", "out/new.json"] {
		let failed: Output = scriptmark(
			dir,
			&[
				"grade",
				"submissions",
				"-t",
				"tests",
				"-o",
				output,
				"--fresh",
			],
		);
		assert!(!failed.status.success());
		assert!(
			stderr(&failed).contains("unexpected outcome"),
			"{}",
			stderr(&failed)
		);
	}
	assert!(!dir.join("out/new.json").exists());
	assert!(!dir.join("out/new.cases.json").exists());
	assert_eq!(
		std::fs::read(dir.join("out/results.json")).unwrap(),
		results
	);
	assert_eq!(frozen(dir), frozen_before);
	let replay: Output = scriptmark(
		dir,
		&[
			"grade",
			"submissions",
			"-t",
			"tests",
			"-o",
			"out/new.json",
			"--replay",
			"out/results.cases.json",
		],
	);
	assert!(!replay.status.success());
	assert!(
		stderr(&replay).contains("frozen answers no longer match"),
		"{}",
		stderr(&replay)
	);
}

#[test]
fn test_grade_freezes_its_inputs_and_will_not_silently_replace_them() {
	let dir = bench();
	let dir = dir.path();
	let grade = |extra: &[&str]| {
		let mut args = GRADE.to_vec();
		args.push("out/results.json");
		args.extend(extra);
		scriptmark(dir, &args)
	};

	let first = grade(&[]);
	assert!(first.status.success(), "{}", stderr(&first));
	assert!(stderr(&first).contains("drew seed"), "{}", stderr(&first));
	let inputs = frozen(dir);
	assert_eq!(inputs.specs["clamp"]["clamp"].cases.len(), 5);

	// Grading again would draw other inputs over the ones this batch was graded on.
	let again = grade(&[]);
	assert!(!again.status.success());
	assert!(
		stderr(&again).contains("holds other inputs (case 'clamp' in 'clamp' differs)"),
		"{}",
		stderr(&again)
	);
	assert_eq!(frozen(dir), inputs, "a refused run replaces nothing");

	let replayed = grade(&["--replay", "out/results.cases.json"]);
	assert!(replayed.status.success(), "{}", stderr(&replayed));
	assert!(!stderr(&replayed).contains("drew seed"));
	assert_eq!(frozen(dir).specs, inputs.specs);

	let fresh = grade(&["--fresh"]);
	assert!(fresh.status.success(), "{}", stderr(&fresh));
	assert_ne!(frozen(dir).specs, inputs.specs);

	let both = grade(&["--fresh", "--replay", "out/results.cases.json"]);
	assert!(!both.status.success());
	assert!(
		stderr(&both).contains("cannot be used with"),
		"{}",
		stderr(&both)
	);
}

#[test]
fn test_run_and_the_archive_freeze_the_same_inputs() {
	let dir = bench();
	let dir = dir.path();
	let ran = scriptmark(
		dir,
		&[
			"run",
			"submissions",
			"-t",
			"tests",
			"-o",
			"out/results.json",
		],
	);
	assert!(ran.status.success(), "{}", stderr(&ran));
	let inputs = frozen(dir);

	let graded = scriptmark(
		dir,
		&[
			"grade",
			"submissions",
			"-t",
			"tests",
			"-o",
			"out/results.json",
			"--replay",
			"out/results.cases.json",
			"--archive",
			"archive",
		],
	);
	assert!(graded.status.success(), "{}", stderr(&graded));
	let archived = Frozen::load(&dir.join("archive/cases_tests.json")).unwrap();
	assert_eq!(archived.specs, inputs.specs);
}

#[test]
fn test_a_bundle_without_templates_freezes_nothing() {
	let dir = tempfile::tempdir().unwrap();
	let dir = dir.path();
	std::fs::create_dir_all(dir.join("tests")).unwrap();
	std::fs::create_dir_all(dir.join("submissions")).unwrap();
	std::fs::write(
		dir.join("tests/test_f.toml"),
		"[meta]\nname = \"f\"\nfile = \"f.py\"\nfunction = \"f\"\nlanguage = \"python\"\n[[cases]]\nname = \"one\"\nargs = [1]\nexpect = 1\n",
	)
	.unwrap();
	std::fs::write(
		dir.join("submissions/alice_f.py"),
		"def f(x):\n    return x\n",
	)
	.unwrap();
	let mut args = GRADE.to_vec();
	args.push("out/results.json");
	let output = scriptmark(dir, &args);
	assert!(output.status.success(), "{}", stderr(&output));
	assert!(!dir.join("out/results.cases.json").exists());
}

/// Writing the drawn seed back, as the note says, keeps the same inputs: the next plain
/// run goes ahead.
#[test]
fn test_a_pasted_drawn_seed_grades_again_without_flags() {
	let dir = bench();
	let dir = dir.path();
	let mut args = GRADE.to_vec();
	args.push("out/results.json");
	let first = scriptmark(dir, &args);
	assert!(first.status.success(), "{}", stderr(&first));
	let inputs = frozen(dir);
	let seed = inputs.specs["clamp"]["clamp"].seed.unwrap();

	let spec = dir.join("tests/test_clamp.toml");
	let text = std::fs::read_to_string(&spec).unwrap();
	std::fs::write(
		&spec,
		text.replace("seed = \"random\"", &format!("seed = {seed}")),
	)
	.unwrap();
	let pasted = scriptmark(dir, &args);
	assert!(pasted.status.success(), "{}", stderr(&pasted));
	assert_eq!(
		frozen(dir).specs["clamp"]["clamp"].cases,
		inputs.specs["clamp"]["clamp"].cases
	);
}

/// A refused run grades nobody, so it offers no seed to keep.
#[test]
fn test_a_refused_run_offers_no_seed() {
	let dir = bench();
	let dir = dir.path();
	let mut args = GRADE.to_vec();
	args.push("out/results.json");
	assert!(scriptmark(dir, &args).status.success());
	let refused = scriptmark(dir, &args);
	assert!(!refused.status.success());
	assert!(
		!stderr(&refused).contains("drew seed"),
		"{}",
		stderr(&refused)
	);
}

/// Frozen inputs beside the results are what those results were graded on: a batch with
/// no templates may not leave an earlier batch's there.
#[test]
fn test_a_batch_without_templates_does_not_keep_old_frozen_inputs() {
	let dir = bench();
	let dir = dir.path();
	let mut args = GRADE.to_vec();
	args.push("out/results.json");
	assert!(scriptmark(dir, &args).status.success());
	std::fs::write(
		dir.join("tests/test_clamp.toml"),
		"[meta]\nname = \"clamp\"\nfile = \"clamp.py\"\nfunction = \"clamp\"\nlanguage = \"python\"\n[[cases]]\nname = \"inside\"\nargs = [5, 0, 10]\nexpect = 5\n",
	)
	.unwrap();
	let refused = scriptmark(dir, &args);
	assert!(!refused.status.success());
	assert!(
		stderr(&refused).contains("holds other inputs (spec 'clamp' differs)"),
		"{}",
		stderr(&refused)
	);
	args.push("--fresh");
	let fresh = scriptmark(dir, &args);
	assert!(fresh.status.success(), "{}", stderr(&fresh));
	assert!(!dir.join("out/results.cases.json").exists());
}

/// A spec whose setup value is drawn per batch: `seed = "random"`, echoed by the student
/// and judged by a teacher checker that reads the value from the scope.
const SETUP_SPEC: &str = r#"
[meta]
name = "echo"
file = "echo.py"
function = "echo"
language = "python"
imports = ["checks.py"]

[[setup]]
id = "data"
generate = "list(int(0, 9), 4, 4)"
seed = "random"

[[cases]]
name = "echo"
args = ["$data"]
check = { function = "is_data" }
"#;

fn setup_bench() -> tempfile::TempDir {
	let dir = tempfile::tempdir().unwrap();
	let write = |name: &str, content: &str| {
		let path = dir.path().join(name);
		std::fs::create_dir_all(path.parent().unwrap()).unwrap();
		std::fs::write(path, content).unwrap();
	};
	write("tests/test_echo.toml", SETUP_SPEC);
	write(
		"tests/checks.py",
		"def is_data(result, expected, data):\n    return result == data\n",
	);
	write(
		"submissions/alice_echo.py",
		"def echo(xs):\n    return xs\n",
	);
	dir
}

/// A generated setup's random seed is recorded and replayed. A later draw may legally
/// produce the same value; changed-input refusal is tested with fixed seeds below.
#[test]
fn test_a_generated_setup_value_is_frozen_and_replayed() {
	let dir = setup_bench();
	let dir = dir.path();
	let grade = |extra: &[&str]| {
		let mut args = GRADE.to_vec();
		args.push("out/results.json");
		args.extend(extra);
		scriptmark(dir, &args)
	};

	let first = grade(&[]);
	assert!(first.status.success(), "{}", stderr(&first));
	assert!(
		stderr(&first).contains("setup 'data' in 'echo' drew seed"),
		"{}",
		stderr(&first)
	);
	let inputs = frozen(dir);
	let made = &inputs.setup["echo"]["data"];
	assert_eq!(made.seed_source, SeedSource::Drawn);

	let replayed = grade(&["--replay", "out/results.cases.json"]);
	assert!(replayed.status.success(), "{}", stderr(&replayed));
	assert!(!stderr(&replayed).contains("drew seed"));
	assert_eq!(frozen(dir).setup, inputs.setup);

	// Writing the drawn seed back, as the note says, keeps the same value.
	let spec = dir.join("tests/test_echo.toml");
	let text = std::fs::read_to_string(&spec).unwrap();
	std::fs::write(
		&spec,
		text.replace("seed = \"random\"", &format!("seed = {}", made.seed)),
	)
	.unwrap();
	let pasted = grade(&[]);
	assert!(pasted.status.success(), "{}", stderr(&pasted));
	assert_eq!(frozen(dir).setup["echo"]["data"].value, made.value);
}

#[test]
fn test_changed_generated_setup_inputs_require_fresh() {
	let temp = setup_bench();
	let dir = temp.path();
	let spec = dir.join("tests/test_echo.toml");
	let fixed = SETUP_SPEC
		.replace("4, 4", "3, 3")
		.replace("seed = \"random\"", "seed = 42");
	std::fs::write(&spec, &fixed).unwrap();
	let args = [
		"grade",
		"submissions",
		"-t",
		"tests",
		"-o",
		"out/results.json",
	];
	let first = scriptmark(dir, &args);
	assert!(first.status.success(), "{}", stderr(&first));
	assert_eq!(
		frozen(dir).setup["echo"]["data"].value,
		serde_json::json!([2, 0, 6])
	);
	let results = std::fs::read(dir.join("out/results.json")).unwrap();
	let inputs = std::fs::read(dir.join("out/results.cases.json")).unwrap();
	std::fs::write(&spec, fixed.replace("seed = 42", "seed = 43")).unwrap();
	let refused = scriptmark(dir, &args);
	assert!(!refused.status.success());
	assert!(stderr(&refused).contains("holds other inputs (setup 'data' in 'echo' differs)"));
	assert_eq!(
		std::fs::read(dir.join("out/results.json")).unwrap(),
		results
	);
	assert_eq!(
		std::fs::read(dir.join("out/results.cases.json")).unwrap(),
		inputs
	);
	let fresh = scriptmark(dir, &[args.as_slice(), &["--fresh"]].concat());
	assert!(fresh.status.success(), "{}", stderr(&fresh));
	assert_eq!(
		frozen(dir).setup["echo"]["data"].value,
		serde_json::json!([3, 7, 8])
	);
}

#[test]
fn test_generated_setup_literals_match_arguments_fresh_and_replayed() {
	use scriptmark_core::models::TestStatus;
	use scriptmark_core::record::Record;
	use scriptmark_core::runner::sandbox::Isolation;
	let temp = setup_bench();
	let dir = temp.path();
	for (name, contents) in [
		(
			"tests/test_echo.toml",
			include_str!("fixtures/setup-literals.toml"),
		),
		(
			"tests/checks.py",
			include_str!("fixtures/setup-literals-checks.py"),
		),
		(
			"submissions/alice_echo.py",
			include_str!("fixtures/setup-literals-student.py"),
		),
		(
			"submissions/bob_echo.py",
			include_str!("fixtures/setup-literals-student.py"),
		),
	] {
		std::fs::write(dir.join(name), contents).unwrap();
	}
	let args = [
		"grade",
		"submissions",
		"-t",
		"tests",
		"-o",
		"out/results.json",
	];
	let mut original = None;
	for replay in [false, true] {
		let mut command = args.to_vec();
		if replay {
			command.extend(["--replay", "out/results.cases.json"]);
		}
		let output = scriptmark(dir, &command);
		assert!(output.status.success(), "{}", stderr(&output));
		let record = Record::load(&dir.join("out/results.json")).unwrap();
		assert_eq!(record.evidence.bundle.isolation, Some(Isolation::Sandboxed));
		assert_eq!(record.evidence.students.len(), 2);
		for student in &record.evidence.students {
			let cases = &student.test_results[0].cases;
			assert_eq!(cases.len(), 8);
			for case in cases {
				let actual: serde_json::Value =
					serde_json::from_str(case.actual.as_deref().unwrap()).unwrap();
				let expected: serde_json::Value =
					serde_json::from_str(case.expected.as_deref().unwrap()).unwrap();
				assert_eq!(actual, expected, "replay={replay}, {case:?}");
				assert_eq!(case.status, TestStatus::Passed, "replay={replay}, {case:?}");
			}
		}
		let saved = frozen(dir);
		assert_eq!(saved.format, 3);
		assert_eq!(
			saved.setup["echo"]["data"].value,
			serde_json::json!("$$literal")
		);
		assert_eq!(
			saved.setup["echo"]["nested"].value,
			serde_json::json!(["$$", "$$$", "ordinary", {"$key": "$$value", "$$key": ["$$nested", 42]}])
		);
		let bytes = std::fs::read(dir.join("out/results.cases.json")).unwrap();
		if let Some(first) = &original {
			assert_eq!(
				&bytes, first,
				"replay keeps the escaped frozen representation"
			);
		} else {
			original = Some(bytes);
		}
	}
}

/// A failing generated case's drawn arguments are in the terminal failure details, as the
/// saved results record them, so the teacher does not open the results file to find them.
#[test]
fn test_failure_details_show_a_generated_cases_arguments() {
	let dir = bench();
	let dir = dir.path();
	// Wrong whatever is drawn: the answer is never above the high bound.
	std::fs::write(
		dir.join("submissions/alice_clamp.py"),
		"def clamp(value, low, high):\n    return high + 1\n",
	)
	.unwrap();
	let mut args = GRADE.to_vec();
	args.push("out/results.json");
	let output = scriptmark(dir, &args);
	assert!(output.status.success(), "{}", stderr(&output));
	let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
	assert!(
		stdout
			.lines()
			.any(|line| line.contains("args:") && line.contains('[')),
		"{stdout}"
	);
}
