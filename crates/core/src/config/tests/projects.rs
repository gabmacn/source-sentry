//! Project ownership, configuration isolation and source roots.

use super::snapshot;
use crate::config::{ConfigSet, LoadError, project_of, project_roots};
use crate::model::SourceGlob;
use crate::model::{RepoPath, resolve_project_source};
use crate::testing::path;

/// Project ownership chooses the nearest tracked marker, by components.
#[test]
fn nearest_project_owns_each_path() {
	let roots = project_roots(&[
		path("app/.source-sentry/source-sentry.yaml"),
		path("app/child/.source-sentry/source-sentry.yaml"),
	]);
	for (file, root) in [
		("other/a.md", ""),
		("app/a.md", "app"),
		("app/child/a.md", "app/child"),
		("app-old/a.md", ""),
	] {
		assert_eq!(project_of(&roots, &path(file)), path(root));
	}
}

/// Configs, scans and series stop at project boundaries.
/// Both source roots and relative parents remain bounded by the repository.
#[test]
fn source_roots_and_globs_use_the_document_project() {
	let project = path("app");
	let document = path("app/docs/a.md");
	for (spelling, expected) in [
		("/src/a.rs", "app/src/a.rs"),
		(":/src/a.rs", "src/a.rs"),
		("../../shared/a.rs", "shared/a.rs"),
	] {
		assert_eq!(
			resolve_project_source(&project, Some(&document), spelling).unwrap(),
			path(expected)
		);
	}
	assert!(
		resolve_project_source(&project, Some(&document), ":/../escape").is_err()
	);
	assert!(resolve_project_source(&project, None, "relative").is_err());
	assert_eq!(
		SourceGlob::compile_project(&project, Some(&document), "/src/*.rs")
			.unwrap()
			.rooted(),
		"/app/src/*.rs"
	);
	assert_eq!(
		SourceGlob::compile_project(&project, None, ":/src/*.rs")
			.unwrap()
			.rooted(),
		"/src/*.rs"
	);
	assert_eq!(
		resolve_project_source(&RepoPath::ROOT, None, ":/src/a.rs").unwrap(),
		path("src/a.rs")
	);
}

/// A nested project's config that ends in `.yml` does not mark a project, so
/// the containing project reports it, from its own root and from inside the
/// directory. The directory's other configs cause no errors of their own.
#[test]
fn a_misnamed_nested_project_config_is_an_error() {
	let misnamed = "app/.source-sentry/source-sentry.yml";
	let nested = [
		(misnamed, "version: 1\ndefine:\n  classes: {secret: {}}\n"),
		(
			"app/docs/source-sentry.yaml",
			"imports: [shared]\nclasses: [secret]\n",
		),
		("app/.source-sentry/presets/shared.yaml", "owners: [team]\n"),
	];
	let outer = (".source-sentry/source-sentry.yaml", "version: 1\n");
	let with_outer = [&[outer], nested.as_slice()].concat();

	for files in [nested.as_slice(), with_outer.as_slice()] {
		for start in ["", "app", "app/docs"] {
			let Err(LoadError::Invalid(errors)) =
				ConfigSet::load_project(&snapshot(files), &path(start))
			else {
				panic!("the misnamed config is refused from `{start}`");
			};
			let [error] = errors.as_slice() else {
				panic!("one error from `{start}`: {errors:?}");
			};
			assert_eq!(
				error.to_string(),
				format!(
					"{misnamed}: `source-sentry.yml` is not a valid config file name. \
					 Rename {misnamed} to end in `.yaml`"
				)
			);
		}
	}
}

/// A nested project's `.yml` file beside its `.yaml` config is left alone, in
/// that project and in the one containing it.
#[test]
fn a_yml_file_beside_a_nested_project_config_is_ignored() {
	let files = snapshot(&[
		("app/.source-sentry/source-sentry.yaml", "version: 1\n"),
		("app/.source-sentry/source-sentry.yml", "not: [a, config\n"),
	]);

	for start in ["", "app"] {
		let configs = ConfigSet::load_project(&files, &path(start)).unwrap();
		assert_eq!(configs.project(), &path(start));
	}
}

/// A paired config whose owner name the commands could not write is
/// refused, the placement separator `@` included.
#[test]
fn paired_configs_with_names_the_commands_cannot_write_are_refused() {
	for owner in ["team@other", "legal team", "über", ".hidden"] {
		let file = format!(".source-sentry/remotes/{owner}.yaml");
		let paired = snapshot(&[(file.as_str(), "owners: [team]\n")]);
		let Err(LoadError::Invalid(errors)) = ConfigSet::load(&paired) else {
			panic!("`{owner}` is refused");
		};
		let [error] = errors.as_slice() else {
			panic!("one error for `{owner}`: {errors:?}");
		};
		assert_eq!(
			error.to_string(),
			format!(
				"{file}: `{owner}.yaml` is not a valid remote owner name. Rename \
				 the paired config and its owner lockfile; owner names use ASCII \
				 letters, digits, `-`, `_` and `.`, not starting with `.`"
			)
		);
	}
	let valid = snapshot(&[(
		".source-sentry/remotes/Legal-Team_2.0.yaml",
		"owners: [team]\n",
	)]);
	assert!(ConfigSet::load(&valid).is_ok());

	let device = ".source-sentry/remotes/aux.yaml";
	let Err(LoadError::Invalid(errors)) =
		ConfigSet::load(&snapshot(&[(device, "owners: [team]\n")]))
	else {
		panic!("`aux` is refused");
	};
	let [error] = errors.as_slice() else {
		panic!("one error for `aux`: {errors:?}");
	};
	assert_eq!(
		error.correction.as_deref(),
		Some(
			"Rename the paired config and its owner lockfile; owner names avoid \
			 the names Windows reserves for devices: `con`, `prn`, `aux`, `nul`, \
			 `com1` to `com9` and `lpt1` to `lpt9`, in any case, alone or before \
			 a `.`"
		)
	);
}
