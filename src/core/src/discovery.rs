//! The local entry point: scan directories of student files and produce an
//! [`AssignmentInput`].
//!
//! Every file that arrives is accounted for. A file whose owner can be identified but
//! whose type nothing runs becomes an `IgnoredFile` diagnostic against that student; a
//! file with no identifiable owner becomes an [`UnmatchedArtifact`]. Nothing is dropped on
//! the floor, and nothing is printed — anomalies are returned as diagnostics for the CLI
//! to render.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::models::{
	Assignment, AssignmentInput, AttemptPolicy, DiagnosticKind, FileOrigin, InputDiagnostic,
	InputSource, RosterMatch, StudentFile, StudentIdentity, StudentKey, StudentSubmission,
	SubmissionAttempt, UnmatchedArtifact, UnmatchedReason, normalize_key,
};
use crate::roster::Roster;

/// Directory archives are expanded into, inside the directory being scanned.
const EXTRACT_DIR: &str = ".scriptmark_extracted";

/// Map file extensions to language identifiers.
///
/// Shared with the Canvas adapter, which classifies downloaded attachments the same way.
pub(crate) fn detect_language(ext: &str) -> Option<&'static str> {
	match ext {
		"py" => Some("python"),
		"cpp" | "cc" | "cxx" => Some("cpp"),
		"c" => Some("c"),
		"java" => Some("java"),
		"js" => Some("javascript"),
		"ts" => Some("typescript"),
		"rs" => Some("rust"),
		"go" => Some("go"),
		_ => None,
	}
}

/// Extract a student key from a filename.
///
/// Convention: `{key}_{rest}.ext` (e.g. `alice_Lab5_1.py` → `alice`). This split is a
/// source default; the key it yields is only
/// ever an unconfirmed [`crate::models::StudentKey::Extracted`] until a roster vouches
/// for it.
fn extract_sid(filename: &str) -> Option<String> {
	let stem = Path::new(filename).file_stem()?.to_str()?;
	// Normalised here rather than at each use: `seen_keys`, `by_key` and the roster-merge
	// coverage set are all keyed on this string, and a token with stray whitespace would
	// otherwise group separately from the identity built out of it.
	let sid = normalize_key(stem.split('_').next()?);
	if sid.is_empty() {
		return None;
	}
	Some(sid)
}

/// Expand every archive in a directory into `{EXTRACT_DIR}/{archive file name}/`.
///
/// Named by the whole file name, not the stem: each expansion clears its directory, so
/// `hw.zip` and `hw.tar` must not share one, and the stem of `...zip` is `..`.
fn extract_archives(
	dir: &Path,
	diagnostics: &mut Vec<InputDiagnostic>,
) -> Vec<crate::archive::ExtractedFile> {
	let extract_root = dir.join(EXTRACT_DIR);
	let mut extracted = Vec::new();

	if dir.is_file() {
		let target = dir
			.parent()
			.unwrap_or(Path::new("."))
			.join(EXTRACT_DIR)
			.join(dir.file_name().expect("a file has a name"));
		return crate::archive::expand(dir, &target, &crate::archive::is_gradeable, diagnostics);
	}
	let Ok(entries) = std::fs::read_dir(dir) else {
		return extracted;
	};

	// Sort: read_dir order is not stable across filesystems.
	let mut archives: Vec<PathBuf> = Vec::new();
	for entry in entries {
		let Ok(path) = entry.map(|entry| entry.path()) else {
			continue;
		};
		if crate::archive::format_of(&path).is_none() {
			continue;
		}
		match std::fs::metadata(&path) {
			Ok(meta) if meta.is_file() => archives.push(path),
			Ok(_) => {}
			Err(e) => diagnostics.push(InputDiagnostic::warning(
				DiagnosticKind::UnreadableDirEntry {
					dir: dir.to_path_buf(),
					reason: format!("{}: {e}", path.display()),
				},
			)),
		}
	}
	archives.sort();

	for archive in archives {
		let name = archive.file_name().expect("a directory entry has a name");
		let target = extract_root.join(name);
		extracted.extend(crate::archive::expand(
			&archive,
			&target,
			&crate::archive::is_gradeable,
			diagnostics,
		));
	}

	extracted
}

/// How to interpret a set of scanned directories.
pub struct LocalInputOptions<'a> {
	pub assignment: Assignment,
	/// The roster of record. Without one, membership is unknown rather than negative.
	pub roster: Option<&'a Roster>,
	pub attempt_policy: AttemptPolicy,
	pub matching: Option<&'a crate::matching::Config>,
}

impl Default for LocalInputOptions<'_> {
	fn default() -> Self {
		Self {
			assignment: Assignment::default(),
			roster: None,
			attempt_policy: AttemptPolicy::Latest,
			matching: None,
		}
	}
}

/// Scan submission directories or explicitly listed files/archives into the unified input.
///
/// Local input has no notion of repeated attempts — inferring them from Canvas download
/// filename tokens would be a matching rule, which is P-673 — so every student gets
/// exactly one attempt.
pub fn load_local_input(
	paths: &[impl AsRef<Path>],
	options: LocalInputOptions<'_>,
) -> Result<AssignmentInput, DiscoveryError> {
	let mut diagnostics: Vec<InputDiagnostic> = Vec::new();
	let mut unmatched: Vec<UnmatchedArtifact> = Vec::new();
	// BTreeMap: iteration order must not depend on hashing.
	let mut by_key: BTreeMap<String, Vec<StudentFile>> = BTreeMap::new();
	// A student who sent only unusable files still submitted something.
	let mut seen_keys: std::collections::BTreeSet<String> = Default::default();
	let default_matching = crate::matching::Config::default();
	let matching = options.matching.unwrap_or(&default_matching);
	matching
		.validate_owners()
		.map_err(|e| DiscoveryError::Matching(e.to_string()))?;

	for path in paths {
		let path = path.as_ref();
		if !path.is_dir() && !path.is_file() {
			return Err(DiscoveryError::InvalidPath(path.to_path_buf()));
		}
	}

	let mut origins: BTreeMap<PathBuf, FileOrigin> = BTreeMap::new();
	let mut extra_dirs: Vec<PathBuf> = Vec::new();
	for path in paths {
		if path.as_ref().is_file() && crate::archive::format_of(path.as_ref()).is_none() {
			continue;
		}
		for extracted in extract_archives(path.as_ref(), &mut diagnostics) {
			if let Some(parent) = extracted.out_path.parent()
				&& !extra_dirs.contains(&parent.to_path_buf())
			{
				extra_dirs.push(parent.to_path_buf());
			}
			origins.insert(
				extracted.out_path,
				FileOrigin::Archive {
					archive: extracted.archive,
					entry: extracted.entry,
				},
			);
		}
	}

	let mut all_paths: Vec<PathBuf> = paths
		.iter()
		.filter(|p| p.as_ref().is_dir())
		.map(|p| p.as_ref().to_path_buf())
		.chain(extra_dirs)
		.collect();
	// Walk nested submissions; never revisit the extraction directory or directory symlinks.
	let mut index = 0;
	while index < all_paths.len() {
		let dir = &all_paths[index];
		let mut children = Vec::new();
		for entry in std::fs::read_dir(dir).map_err(|e| DiscoveryError::IoError(dir.clone(), e))? {
			let entry = entry.map_err(|e| DiscoveryError::IoError(dir.clone(), e))?;
			if entry
				.file_type()
				.map_err(|e| DiscoveryError::IoError(dir.clone(), e))?
				.is_dir()
				&& !crate::archive::is_noise(&entry.file_name().to_string_lossy())
				&& entry.file_name() != EXTRACT_DIR
			{
				children.push(entry.path());
			}
		}
		children.sort();
		for child in children {
			if !all_paths.contains(&child) {
				if !child
					.components()
					.any(|part| part.as_os_str() == EXTRACT_DIR)
				{
					for extracted in extract_archives(&child, &mut diagnostics) {
						if let Some(parent) = extracted.out_path.parent()
							&& !all_paths.contains(&parent.to_path_buf())
						{
							all_paths.push(parent.to_path_buf());
						}
						origins.insert(
							extracted.out_path,
							FileOrigin::Archive {
								archive: extracted.archive,
								entry: extracted.entry,
							},
						);
					}
				}
				all_paths.push(child);
			}
		}
		index += 1;
	}

	// Files named explicitly were chosen by the teacher, so they are never noise.
	let explicit: std::collections::BTreeSet<PathBuf> = paths
		.iter()
		.filter(|p| p.as_ref().is_file())
		.map(|p| p.as_ref().to_path_buf())
		.collect();
	let mut files = explicit.clone();
	for dir_path in &all_paths {
		let entries = std::fs::read_dir(dir_path)
			.map_err(|e| DiscoveryError::IoError(dir_path.clone(), e))?;

		for entry in entries {
			// Not `path().is_file()`: that turns a metadata failure into "not a file", so
			// a submission we merely failed to stat would be read as 缺交. `fs::metadata`
			// follows symlinks exactly as `is_file()` did, but hands back the error.
			// (`DirEntry::metadata` would not — on Unix it is `symlink_metadata`, which
			// would silently stop grading symlinked submissions.)
			match entry.map(|entry| entry.path()) {
				Ok(path) => match std::fs::metadata(&path) {
					Ok(meta) if meta.is_file() => {
						files.insert(path);
					}
					Ok(_) => {}
					Err(e) => diagnostics.push(InputDiagnostic::warning(
						DiagnosticKind::UnreadableDirEntry {
							dir: dir_path.clone(),
							reason: format!("{}: {e}", path.display()),
						},
					)),
				},
				Err(e) => diagnostics.push(InputDiagnostic::warning(
					DiagnosticKind::UnreadableDirEntry {
						dir: dir_path.clone(),
						reason: e.to_string(),
					},
				)),
			}
		}
	}
	for path in files {
		let is_extracted = path.components().any(|c| c.as_os_str() == EXTRACT_DIR);
		let Some(filename) = path.file_name().and_then(|n| n.to_str()) else {
			continue;
		};
		if crate::archive::is_noise(filename) && !explicit.contains(&path) {
			continue;
		}

		let ext = path
			.extension()
			.and_then(|e| e.to_str())
			.unwrap_or("")
			.to_lowercase();
		// A file out of an archive takes its key from the archive's name; the files
		// within it are named by the student.
		let default_key = if let Some(FileOrigin::Archive { archive, .. }) = origins.get(&path) {
			archive
				.file_name()
				.and_then(|n| n.to_str())
				.and_then(extract_sid)
		} else {
			extract_sid(filename)
		};
		let owner_path = match origins.get(&path) {
			Some(FileOrigin::Archive { archive, .. }) => archive,
			_ => &path,
		};
		// Rules see a path below a scanned directory. An explicit file or archive has no such
		// root, so they see its name alone, never the directories above it.
		let relative = paths
			.iter()
			.filter(|root| root.as_ref().is_dir())
			.filter_map(|root| owner_path.strip_prefix(root.as_ref()).ok())
			.min_by_key(|p| p.components().count())
			.unwrap_or_else(|| Path::new(owner_path.file_name().unwrap_or_default()));
		let owner = matching
			.owner(relative, owner_path, default_key)
			.map_err(|e| DiscoveryError::Matching(e.to_string()))?;
		if owner.state == crate::matching::State::Ambiguous {
			diagnostics.push(InputDiagnostic::error(DiagnosticKind::AmbiguousOwner {
				path: path.clone(),
				decision: owner.clone(),
			}));
		}
		let key = owner.selected.clone();
		// Even an empty/unreadable archive records receipt under the teacher's owner rule.
		if !is_extracted && crate::archive::format_of(&path).is_some() {
			match key {
				Some(key) => {
					seen_keys.insert(key);
				}
				None => unmatched.push(UnmatchedArtifact {
					path: path.clone(),
					reason: UnmatchedReason::NoStudentKey,
				}),
			}
			continue;
		}

		let language = detect_language(&ext);

		match (key, language) {
			(Some(key), Some(language)) => {
				seen_keys.insert(key.clone());
				let origin = origins.get(&path).cloned().unwrap_or(FileOrigin::Direct);
				let mut file = StudentFile::direct(path.clone(), language).with_origin(origin);
				file.owner = Some(owner);
				by_key.entry(key).or_default().push(file);
			}
			(Some(key), None) => {
				// Owner known, type unusable: the student submitted, just not code.
				diagnostics.push(crate::archive::archive_or_ignored(&key, &path));
				seen_keys.insert(key);
			}
			(None, language) => unmatched.push(UnmatchedArtifact {
				path: path.clone(),
				reason: if language.is_some() {
					UnmatchedReason::NoStudentKey
				} else {
					UnmatchedReason::UnsupportedType
				},
			}),
		}
	}

	let mut students: Vec<StudentSubmission> = Vec::new();
	// Keyed on the value, not its rendering: `Display` prefixes are not escaped, so a 学号
	// that literally reads `canvas:5` would otherwise collide with `CanvasUser(5)`.
	let mut covered: std::collections::BTreeSet<StudentKey> = Default::default();
	let mut covered_canvas_ids: std::collections::BTreeSet<u64> = Default::default();

	for key in &seen_keys {
		let mut files = by_key.remove(key).unwrap_or_default();
		files.sort_by(|a, b| a.path.cmp(&b.path));

		let mut identity = StudentIdentity::extracted(key);
		let roster_match = match options.roster {
			None => RosterMatch::NoRoster,
			Some(roster) => match roster.lookup(&identity.key) {
				Some(i) => {
					identity.confirm_number();
					identity.name = roster.entries[i].name.clone();
					identity.canvas_user_id = roster.entries[i].canvas_user_id;
					covered.insert(identity.key.clone());
					covered_canvas_ids.extend(identity.canvas_user_id);
					RosterMatch::Matched(i)
				}
				None => {
					diagnostics.push(InputDiagnostic::warning(DiagnosticKind::NotOnRoster {
						key: key.clone(),
					}));
					RosterMatch::NotInRoster
				}
			},
		};

		let attempt = SubmissionAttempt::new(1).with_files(files);
		students.push(StudentSubmission::received(
			identity,
			roster_match,
			vec![attempt],
			options.attempt_policy,
		));
	}

	// A roster student who sent nothing must still appear — that is the whole point of
	// having a roster of record. Duplicate rows for one number yield one student carrying
	// every row it matched, not one student per row.
	if let Some(roster) = options.roster {
		for entry in &roster.entries {
			if !covered.insert(entry.key.clone()) {
				continue;
			}
			// A roster that names one person under both a 学号 and a Canvas id must not
			// count them twice.
			if entry
				.canvas_user_id
				.is_some_and(|id| covered_canvas_ids.contains(&id))
			{
				continue;
			}
			covered_canvas_ids.extend(entry.canvas_user_id);
			let Some(index) = roster.lookup(&entry.key) else {
				continue;
			};
			let mut identity = match &entry.key {
				StudentKey::CanvasUser(id) => StudentIdentity::canvas_user(*id),
				key => StudentIdentity::number(key.raw()),
			};
			identity.name = entry.name.clone();
			identity.canvas_user_id = identity.canvas_user_id.or(entry.canvas_user_id);
			// Local input has no notion of excused or missing — only Canvas fills it, and
			// a default here would be a false statement rather than a neutral one.
			students.push(StudentSubmission::not_submitted(identity, index, None));
		}
	}

	let mut input = AssignmentInput {
		assignment: options.assignment,
		source: InputSource::Local {
			scanned_dirs: paths.iter().map(|p| p.as_ref().to_path_buf()).collect(),
			roster_path: options
				.roster
				.and_then(|r| r.entries.first())
				.and_then(|e| e.location.as_ref())
				.and_then(|l| l.file.clone()),
		},
		roster: options.roster.cloned(),
		students,
		attempt_policy: options.attempt_policy,
		unmatched,
		diagnostics,
	};

	if let Some(roster) = options.roster {
		input.diagnostics.extend(roster.diagnostics.iter().cloned());
	}
	let zero_padded = input.detect_zero_padded_variants();
	input.diagnostics.extend(zero_padded);

	Ok(input.sorted())
}

#[derive(Debug, thiserror::Error)]
pub enum DiscoveryError {
	#[error("invalid matching rules: {0}")]
	Matching(String),
	#[error("not a submission file or directory: {0}")]
	InvalidPath(std::path::PathBuf),
	#[error("IO error reading {0}: {1}")]
	IoError(std::path::PathBuf, std::io::Error),
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::models::{DiagnosticSeverity, StudentKey, SubmissionOutcome};

	fn scan(dir: &Path) -> AssignmentInput {
		load_local_input(&[dir], LocalInputOptions::default()).unwrap()
	}

	fn scan_with(dir: &Path, roster: &Roster) -> AssignmentInput {
		load_local_input(
			&[dir],
			LocalInputOptions {
				roster: Some(roster),
				..Default::default()
			},
		)
		.unwrap()
	}

	#[test]
	fn test_extract_sid() {
		assert_eq!(extract_sid("alice_Lab5_1.py"), Some("alice".to_string()));
		assert_eq!(extract_sid("bob_hw3.py"), Some("bob".to_string()));
		assert_eq!(
			extract_sid("student123_final.cpp"),
			Some("student123".to_string())
		);
		assert_eq!(extract_sid("_invalid.py"), None);
	}

	#[test]
	fn test_detect_language() {
		assert_eq!(detect_language("py"), Some("python"));
		assert_eq!(detect_language("cpp"), Some("cpp"));
		assert_eq!(detect_language("java"), Some("java"));
		assert_eq!(detect_language("txt"), None);
	}

	#[test]
	fn test_discover_submissions() {
		let dir = tempfile::tempdir().unwrap();
		std::fs::write(dir.path().join("alice_Lab5.py"), "pass").unwrap();
		std::fs::write(dir.path().join("bob_Lab5.py"), "pass").unwrap();
		std::fs::write(dir.path().join("alice_Lab6.py"), "pass").unwrap();

		let input = scan(dir.path());
		assert_eq!(input.student_count(), 2);
		assert_eq!(input.students[0].files().len(), 2); // alice
		assert_eq!(input.students[1].files().len(), 1); // bob
		assert_eq!(input.languages(), vec!["python"]);
		// With no roster, membership is unknown rather than negative.
		assert!(
			input
				.students
				.iter()
				.all(|s| s.roster_match == RosterMatch::NoRoster)
		);
		assert_eq!(
			input.with_outcome(SubmissionOutcome::NotSubmitted).count(),
			0
		);
	}

	#[test]
	fn test_discover_extracts_zip_archives_and_records_provenance() {
		let dir = tempfile::tempdir().unwrap();
		std::fs::write(dir.path().join("alice_Lab5.py"), "pass").unwrap();

		let zip_path = dir.path().join("bob_12345_67890_Lab5.zip");
		let file = std::fs::File::create(&zip_path).unwrap();
		let mut zip = zip::ZipWriter::new(file);
		zip.start_file("src/Lab5.py", zip::write::SimpleFileOptions::default())
			.unwrap();
		use std::io::Write;
		zip.write_all(b"def foo(): return 42").unwrap();
		zip.finish().unwrap();

		let input = scan(dir.path());
		assert_eq!(input.student_count(), 2);

		let bob = input
			.students
			.iter()
			.find(|s| s.key().raw() == "bob")
			.expect("bob");
		// The in-archive path survives flattening.
		assert_eq!(
			bob.files()[0].origin,
			FileOrigin::Archive {
				archive: zip_path.clone(),
				entry: "src/Lab5.py".to_string(),
			}
		);

		// A second run extracts again and must report the same file, from the same place.
		let again = scan(dir.path());
		let bob_again = again
			.students
			.iter()
			.find(|s| s.key().raw() == "bob")
			.expect("bob");
		assert_eq!(bob_again.files()[0].path, bob.files()[0].path);
		assert_eq!(bob_again.files()[0].origin, bob.files()[0].origin);
	}

	fn zip_at(path: &Path, entries: &[(&str, &str)]) {
		use std::io::Write as _;
		let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
		for (entry, body) in entries {
			zip.start_file(*entry, zip::write::SimpleFileOptions::default())
				.unwrap();
			zip.write_all(body.as_bytes()).unwrap();
		}
		zip.finish().unwrap();
	}

	fn bodies(student: &StudentSubmission) -> Vec<(String, String)> {
		student
			.files()
			.iter()
			.map(|f| (f.file_name(), std::fs::read_to_string(&f.path).unwrap()))
			.collect()
	}

	/// P-868: the student replaces `bob_hw.zip`, fixing `sum.py` and renaming `util.py`.
	/// The scan grades the new bytes, and the old `util.py` does not linger in the
	/// extraction to be picked up as a submission of its own.
	#[test]
	fn test_a_replaced_archive_is_scanned_from_its_new_contents() {
		let dir = tempfile::tempdir().unwrap();
		let zip_path = dir.path().join("bob_hw.zip");
		zip_at(&zip_path, &[("sum.py", "wrong"), ("util.py", "u")]);
		let first = scan(dir.path());
		assert_eq!(
			bodies(&first.students[0]),
			[
				("sum.py".into(), "wrong".into()),
				("util.py".into(), "u".into())
			]
		);

		zip_at(&zip_path, &[("sum.py", "right"), ("helpers.py", "u")]);
		let input = scan(dir.path());

		let keys: Vec<String> = input.students.iter().map(|s| s.key().raw()).collect();
		assert_eq!(keys, ["bob"]);
		assert_eq!(
			bodies(&input.students[0]),
			[
				("helpers.py".into(), "u".into()),
				("sum.py".into(), "right".into())
			]
		);
		assert!(input.unmatched.is_empty(), "got {:?}", input.unmatched);
	}

	/// `bob_hw.zip` and `bob_hw.tar` share a stem. Each archive gets its own extraction, so
	/// refreshing one never deletes or relabels the other's files.
	#[test]
	fn test_archives_sharing_a_stem_keep_separate_extractions() {
		let dir = tempfile::tempdir().unwrap();
		let zip_path = dir.path().join("bob_hw.zip");
		zip_at(&zip_path, &[("lab.py", "from zip")]);
		let tar_path = dir.path().join("bob_hw.tar");
		{
			let mut tar = tar::Builder::new(std::fs::File::create(&tar_path).unwrap());
			let mut header = tar::Header::new_gnu();
			header.set_size(8);
			header.set_mode(0o644);
			header.set_cksum();
			tar.append_data(&mut header, "lab.py", &b"from tar"[..])
				.unwrap();
			tar.finish().unwrap();
		}

		for _ in 0..2 {
			let input = scan(dir.path());
			let bob = &input.students[0];
			let mut got: Vec<(PathBuf, String)> = bob
				.files()
				.iter()
				.map(|f| match &f.origin {
					FileOrigin::Archive { archive, .. } => {
						(archive.clone(), std::fs::read_to_string(&f.path).unwrap())
					}
					other => panic!("not from an archive: {other:?}"),
				})
				.collect();
			got.sort();
			assert_eq!(
				got,
				[
					(tar_path.clone(), "from tar".to_string()),
					(zip_path.clone(), "from zip".to_string())
				]
			);
		}
	}

	/// The stem of `...zip` is `..` and of `..zip` is `.`, so an extraction directory named
	/// after the stem would be the scanned directory itself, or every archive's extraction
	/// at once. Refreshing that would delete the submissions.
	#[test]
	fn test_extraction_stays_inside_its_own_directory_whatever_the_archive_is_called() {
		let dir = tempfile::tempdir().unwrap();
		std::fs::write(dir.path().join("alice_sum.py"), "a").unwrap();
		zip_at(&dir.path().join("bob_hw.zip"), &[("sum.py", "b")]);
		zip_at(&dir.path().join("...zip"), &[("x.py", "x")]);
		zip_at(&dir.path().join("..zip"), &[("y.py", "y")]);

		for _ in 0..2 {
			let input = scan(dir.path());
			let bob = input
				.students
				.iter()
				.find(|s| s.key().raw() == "bob")
				.expect("bob");
			assert_eq!(bodies(bob), [("sum.py".into(), "b".into())]);
		}
		assert_eq!(
			std::fs::read_to_string(dir.path().join("alice_sum.py")).unwrap(),
			"a"
		);
		// Each archive landed in its own directory, and nothing beside the submissions.
		let extracted = dir.path().join(EXTRACT_DIR);
		assert!(extracted.join("...zip/x.py").is_file());
		assert!(extracted.join("..zip/y.py").is_file());
		assert!(!dir.path().join("x.py").exists());
		assert!(!dir.path().join("y.py").exists());
	}

	/// Characterisation test for the zip-bomb guards, written before P-670 lifts this loop
	/// into a shared `expand_archive` that Canvas attachments also feed. An oversized entry
	/// must be reported and skipped *without* taking its archive-mates down with it — the
	/// rollback of the claim, the provenance and the counters is the part a refactor is
	/// most likely to break silently.
	#[test]
	fn test_an_oversized_archive_entry_is_skipped_without_losing_its_neighbours() {
		let dir = tempfile::tempdir().unwrap();
		let zip_path = dir.path().join("dave_Lab5.zip");
		let file = std::fs::File::create(&zip_path).unwrap();
		let mut zip = zip::ZipWriter::new(file);
		use std::io::Write;

		// Zero-filled, so 6 MB of declared size deflates to a few KB on disk.
		zip.start_file("big.py", zip::write::SimpleFileOptions::default())
			.unwrap();
		zip.write_all(&vec![
			0u8;
			(crate::archive::MAX_FILE_SIZE + 1_000_000) as usize
		])
		.unwrap();
		zip.start_file("good.py", zip::write::SimpleFileOptions::default())
			.unwrap();
		zip.write_all(b"def foo(): return 42").unwrap();
		zip.finish().unwrap();

		let input = scan(dir.path());

		let skipped: Vec<&InputDiagnostic> = input
			.diagnostics
			.iter()
			.filter(|d| matches!(&d.kind, DiagnosticKind::ArchiveEntrySkipped { .. }))
			.collect();
		assert_eq!(
			skipped.len(),
			1,
			"expected exactly one skipped entry, got {:?}",
			input.diagnostics
		);
		assert!(
			matches!(
				&skipped[0].kind,
				DiagnosticKind::ArchiveEntrySkipped { entry, reason, .. }
					if entry == "big.py" && reason.contains(&crate::archive::MAX_FILE_SIZE.to_string())
			),
			"the diagnostic must name the entry and the limit it broke, got {:?}",
			skipped[0].kind
		);

		// The neighbour still arrives, and the oversized entry left nothing behind.
		let dave = input
			.students
			.iter()
			.find(|s| s.key().raw() == "dave")
			.expect("dave");
		let names: Vec<String> = dave.files().iter().map(|f| f.file_name()).collect();
		assert_eq!(names, vec!["good.py".to_string()]);
	}

	/// A bare `.gz` is one compressed stream with no archive inside it, so there is nothing
	/// to select from — but the student's file *is* in there, which is a different problem
	/// from a stray PDF and gets a Warning rather than a dim note.
	#[test]
	fn test_a_container_we_cannot_open_says_so_instead_of_ignoring_it() {
		let dir = tempfile::tempdir().unwrap();
		std::fs::write(dir.path().join("dave_hw.gz"), b"\x1f\x8b\x08\x00").unwrap();
		std::fs::write(dir.path().join("erin_hw.pdf"), b"%PDF-1.4").unwrap();

		let input = scan(dir.path());

		let unsupported: Vec<_> = input
			.diagnostics
			.iter()
			.filter(|d| matches!(&d.kind, DiagnosticKind::UnsupportedArchive { .. }))
			.collect();
		assert_eq!(unsupported.len(), 1, "got {:?}", input.diagnostics);
		assert!(matches!(
			&unsupported[0].kind,
			DiagnosticKind::UnsupportedArchive { key, format, .. }
				if key == "dave" && format == "gzip"
		));
		assert_eq!(unsupported[0].severity, DiagnosticSeverity::Warning);

		// The PDF stays an Info-level note: it was never going to be graded.
		assert!(input.diagnostics.iter().any(|d| matches!(
			&d.kind,
			DiagnosticKind::IgnoredFile { key, .. } if key == "erin"
		)));
	}

	/// A truncated RAR is now a *readable format that failed*, not an unknown one — the
	/// difference a teacher needs, because one means "ask for a zip" and the other means
	/// "the upload is broken, ask again".
	#[test]
	fn test_a_corrupt_rar_reports_the_read_failure_not_an_unsupported_format() {
		let dir = tempfile::tempdir().unwrap();
		std::fs::write(dir.path().join("dave_hw.rar"), b"Rar!\x1a\x07\x00").unwrap();

		let input = scan(dir.path());

		assert!(
			input
				.diagnostics
				.iter()
				.any(|d| matches!(&d.kind, DiagnosticKind::ArchiveUnreadable { .. })),
			"got {:?}",
			input.diagnostics
		);
		assert!(
			!input
				.diagnostics
				.iter()
				.any(|d| matches!(&d.kind, DiagnosticKind::UnsupportedArchive { .. }))
		);
	}

	/// An archive that opens but yields nothing leaves its owner `SubmittedEmpty`, which on
	/// its own reads exactly like never having submitted.
	#[test]
	fn test_an_empty_archive_explains_itself() {
		let dir = tempfile::tempdir().unwrap();
		let zip_path = dir.path().join("frank_hw.zip");
		let file = std::fs::File::create(&zip_path).unwrap();
		zip::ZipWriter::new(file).finish().unwrap();

		let input = scan(dir.path());

		assert!(
			input.diagnostics.iter().any(|d| matches!(
				&d.kind,
				DiagnosticKind::ArchiveEmpty { archive } if archive == &zip_path
			)),
			"an empty archive must not be silent, got {:?}",
			input.diagnostics
		);
	}

	#[test]
	fn test_archive_name_collision_is_reported_not_dropped() {
		let dir = tempfile::tempdir().unwrap();
		let zip_path = dir.path().join("carol_Lab5.zip");
		let file = std::fs::File::create(&zip_path).unwrap();
		let mut zip = zip::ZipWriter::new(file);
		use std::io::Write;
		for folder in ["a", "b"] {
			zip.start_file(
				format!("{folder}/Lab5.py"),
				zip::write::SimpleFileOptions::default(),
			)
			.unwrap();
			zip.write_all(b"pass").unwrap();
		}
		zip.finish().unwrap();

		let input = scan(dir.path());
		assert!(
			input
				.diagnostics
				.iter()
				.any(|d| matches!(&d.kind, DiagnosticKind::ArchiveNameCollision { .. })),
			"expected a collision diagnostic, got {:?}",
			input.diagnostics
		);
	}

	#[test]
	fn test_unusable_file_makes_the_owner_submitted_empty() {
		let dir = tempfile::tempdir().unwrap();
		std::fs::write(dir.path().join("2024010005_notes.txt"), "hello").unwrap();

		let roster = Roster::from_pairs(&[("2024010005", "Eve")]);
		let input = scan_with(dir.path(), &roster);

		assert_eq!(input.student_count(), 1);
		assert_eq!(
			input.students[0].outcome(),
			SubmissionOutcome::SubmittedEmpty
		);
		assert!(input.unmatched.is_empty());
		assert!(
			input
				.diagnostics
				.iter()
				.any(|d| matches!(&d.kind, DiagnosticKind::IgnoredFile { .. }))
		);
	}

	#[cfg(unix)]
	#[test]
	fn test_a_file_we_cannot_stat_is_reported_not_treated_as_absent() {
		let dir = tempfile::tempdir().unwrap();
		std::fs::write(dir.path().join("2024010001_lab1.py"), "pass").unwrap();
		// A dangling symlink: `metadata()` fails on it exactly as it would for a file
		// whose metadata cannot be read.
		std::os::unix::fs::symlink(
			dir.path().join("gone.py"),
			dir.path().join("2024010002_lab1.py"),
		)
		.unwrap();

		let input = scan(dir.path());

		// The healthy submission is unaffected...
		assert_eq!(input.student_count(), 1);
		// ...and the one we could not stat leaves a trace rather than vanishing.
		assert!(
			input
				.diagnostics
				.iter()
				.any(|d| matches!(&d.kind, DiagnosticKind::UnreadableDirEntry { .. })),
			"expected an UnreadableDirEntry diagnostic, got {:?}",
			input.diagnostics
		);
	}

	#[cfg(unix)]
	#[test]
	fn test_a_symlinked_submission_is_still_graded() {
		let dir = tempfile::tempdir().unwrap();
		// The target lives outside the scanned directory, so only the link is discovered.
		let elsewhere = tempfile::tempdir().unwrap();
		let real = elsewhere.path().join("real.py");
		std::fs::write(&real, "pass").unwrap();
		std::os::unix::fs::symlink(&real, dir.path().join("2024010001_lab1.py")).unwrap();

		// `is_file()` followed symlinks, so switching to a non-following stat would have
		// quietly stopped grading these.
		let input = scan(dir.path());
		assert_eq!(input.student_count(), 1);
		assert_eq!(input.students[0].outcome(), SubmissionOutcome::Executable);
	}

	#[test]
	fn test_keyless_file_becomes_an_unmatched_artifact() {
		let dir = tempfile::tempdir().unwrap();
		std::fs::write(dir.path().join("_notes_v2.py"), "pass").unwrap();

		let input = scan(dir.path());
		assert_eq!(input.student_count(), 0);
		assert_eq!(input.unmatched.len(), 1);
		assert_eq!(input.unmatched[0].reason, UnmatchedReason::NoStudentKey);
	}

	#[test]
	fn test_roster_students_who_did_not_submit_survive() {
		let dir = tempfile::tempdir().unwrap();
		std::fs::write(dir.path().join("2024010001_lab1.py"), "pass").unwrap();

		let roster = Roster::from_pairs(&[("2024010001", "Alice"), ("2024010004", "Dan")]);
		let input = scan_with(dir.path(), &roster);

		assert_eq!(input.student_count(), 2);
		let dan = input
			.students
			.iter()
			.find(|s| s.key().raw() == "2024010004")
			.expect("the non-submitter must not disappear");
		assert_eq!(dan.outcome(), SubmissionOutcome::NotSubmitted);
		assert_eq!(dan.identity.name.as_deref(), Some("Dan"));
		assert_eq!(dan.roster_match, RosterMatch::Matched(1));
	}

	#[test]
	fn test_submitter_absent_from_roster_is_kept_as_unmatched() {
		let dir = tempfile::tempdir().unwrap();
		std::fs::write(dir.path().join("9999999999_lab1.py"), "pass").unwrap();

		let roster = Roster::from_pairs(&[("2024010001", "Alice")]);
		let input = scan_with(dir.path(), &roster);

		let stranger = input
			.students
			.iter()
			.find(|s| s.key().raw() == "9999999999")
			.expect("stranger");
		assert_eq!(stranger.outcome(), SubmissionOutcome::ReceivedUnmatched);
		// Unconfirmed by any roster, so the key stays a bare extracted token.
		assert!(matches!(stranger.key(), StudentKey::Extracted(_)));
		assert_eq!(stranger.identity.key.to_string(), "local:9999999999");
	}

	#[test]
	fn test_leading_zero_pair_stays_distinct_and_is_flagged() {
		let dir = tempfile::tempdir().unwrap();
		std::fs::write(dir.path().join("0024010003_lab1.py"), "pass").unwrap();
		std::fs::write(dir.path().join("24010003_lab1.py"), "pass").unwrap();

		let roster = Roster::from_pairs(&[("0024010003", "Carol"), ("24010003", "Dave")]);
		let input = scan_with(dir.path(), &roster);

		assert_eq!(input.student_count(), 2);
		assert_eq!(input.students[0].identity.name.as_deref(), Some("Carol"));
		assert_eq!(input.students[1].identity.name.as_deref(), Some("Dave"));
		assert!(
			input
				.diagnostics
				.iter()
				.any(|d| matches!(&d.kind, DiagnosticKind::SuspectedZeroPaddedVariant { .. }))
		);
	}

	#[test]
	fn test_a_repeated_roster_row_yields_one_student() {
		let dir = tempfile::tempdir().unwrap();
		std::fs::write(dir.path().join("2024010001_lab1.py"), "pass").unwrap();

		// The same person listed twice — merged before the submission ever looks them up.
		let roster = Roster::from_pairs(&[("2024010001", "Alice"), ("2024010001", "Alice")]);
		let input = scan_with(dir.path(), &roster);

		assert_eq!(input.student_count(), 1);
		assert_eq!(input.students[0].roster_match, RosterMatch::Matched(0));
		assert_eq!(input.students[0].identity.name.as_deref(), Some("Alice"));
		assert_eq!(input.students[0].outcome(), SubmissionOutcome::Executable);
	}

	#[test]
	fn test_a_repeated_roster_row_does_not_spawn_a_phantom_non_submitter() {
		let dir = tempfile::tempdir().unwrap();
		let roster = Roster::from_pairs(&[("2024010004", "Dan"), ("2024010004", "Dan")]);
		let input = scan_with(dir.path(), &roster);

		// One row per person, whether or not they submitted — two would collide on
		// student_id the moment anything tried to persist them.
		assert_eq!(input.student_count(), 1);
		assert_eq!(input.students[0].outcome(), SubmissionOutcome::NotSubmitted);
	}

	#[test]
	fn test_a_contradictory_roster_surfaces_as_an_error_not_a_warning() {
		let dir = tempfile::tempdir().unwrap();
		let roster_path = dir.path().join("roster.csv");
		std::fs::write(
			&roster_path,
			"name,class,student_id\nAlice Wu,A,2024010001\nAlice Chen,B,2024010001\n",
		)
		.unwrap();
		let roster = crate::roster::load_roster(&roster_path).unwrap();

		let subs = dir.path().join("subs");
		std::fs::create_dir(&subs).unwrap();
		std::fs::write(subs.join("2024010001_lab1.py"), "pass").unwrap();
		let input = load_local_input(
			&[&subs],
			LocalInputOptions {
				roster: Some(&roster),
				..Default::default()
			},
		)
		.unwrap();

		// The CLI refuses to grade while this is present — attributing this submission to
		// either name would be a coin flip.
		let errors: Vec<_> = input.errors().collect();
		assert_eq!(errors.len(), 1);
		assert!(matches!(
			&errors[0].kind,
			DiagnosticKind::ConflictingRosterEntry { .. }
		));
	}

	#[test]
	fn test_output_is_byte_identical_across_runs() {
		let dir = tempfile::tempdir().unwrap();
		for i in 0..12 {
			std::fs::write(dir.path().join(format!("s{i:04}_lab1.py")), "pass").unwrap();
		}
		std::fs::write(dir.path().join("_orphan.py"), "pass").unwrap();
		std::fs::write(dir.path().join("s0003_notes.txt"), "hi").unwrap();

		let first = serde_json::to_string(&scan(dir.path())).unwrap();
		let second = serde_json::to_string(&scan(dir.path())).unwrap();
		assert_eq!(first, second);
	}

	#[test]
	fn test_explicit_files_are_accepted_but_missing_paths_are_an_error() {
		let dir = tempfile::tempdir().unwrap();
		let file = dir.path().join("a.py");
		std::fs::write(&file, "pass").unwrap();

		let input = load_local_input(&[&file], LocalInputOptions::default()).unwrap();
		assert_eq!(input.student_count(), 1);
		let missing = dir.path().join("missing.py");
		let err = load_local_input(&[&missing], LocalInputOptions::default()).unwrap_err();
		assert!(matches!(err, DiscoveryError::InvalidPath(_)));
	}
}
