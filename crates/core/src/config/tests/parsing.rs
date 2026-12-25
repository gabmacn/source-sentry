//! Each kind of config with its allowed and forbidden keys, and the strict YAML
//! hazards.

use super::{
	BASE, REPOSITORY, assert_forbidden, directory_error, errors, load,
	only_error, repository_error,
};
use crate::config::{ConfigErrorKind, ConfigKind};
use crate::model::{Outcome, Position};
use crate::testing::path;

#[test]
fn the_approved_examples_load() {
	let configs = load(&[
		(
			REPOSITORY,
			include_str!("../../../../../structure/repository-config.example.yaml"),
		),
		(".source-sentry/presets/engineering.yaml", ""),
		(".source-sentry/presets/common.yaml", ""),
		(
			".source-sentry/presets/logs.yaml",
			include_str!("../../../../../structure/preset.example.yaml"),
		),
		(
			"docs/source-sentry.yaml",
			include_str!("../../../../../structure/directory-config.example.yaml"),
		),
		(
			".source-sentry/remotes/legal.yaml",
			include_str!("../../../../../structure/remote-config.example.yaml"),
		),
	]);
	assert_eq!(configs.version().value, 1);
	assert_eq!(configs.time_zone().value, "UTC");
	assert_eq!(configs.classes().len(), 4);
	assert!(configs.contexts().contains_key("production"));
	let docs = configs.settings(&path("docs"));
	assert_eq!(docs.series.len(), 2);
	let reread = docs.defaults.reread.unwrap();
	assert_eq!(reread.value.unwrap().rrule, "FREQ=MONTHLY;BYDAY=1MO");
	assert_eq!(reread.origin.file(), Some(&path("docs/source-sentry.yaml")));
	let legal = configs.remote_settings("legal");
	assert_eq!(legal.defaults.grace.map(|grace| grace.value), Some(14));
}

#[test]
fn a_repository_config_allows_its_own_keys() {
	let configs = load(&[(
		REPOSITORY,
		&format!(
			"{BASE}time-zone: 'Europe/Madrid'\nimports: []\nclasses: ['privacy']\n\
			 owners: ['legal']\nschedule:\n  grace: 3\ndocuments:\n  include: ['*.md']\n\
			 rules:\n  production: []\nseries: {{}}\n"
		),
	)]);
	assert_eq!(configs.time_zone().value, "Europe/Madrid");
	assert_eq!(configs.time_zone().origin.file(), Some(&path(REPOSITORY)));
}

#[test]
fn a_repository_config_rejects_root_and_inherit() {
	assert_forbidden(&repository_error("root: true\n"), "root");
	assert_forbidden(&repository_error("inherit: false\n"), "inherit");
}

#[test]
fn a_repository_config_must_pin_a_supported_version() {
	let missing = only_error(&[(REPOSITORY, "time-zone: 'UTC'\n")]);
	assert_eq!(
		missing.kind,
		ConfigErrorKind::MissingSetting {
			key: "version".to_owned()
		}
	);
	let unsupported = only_error(&[(REPOSITORY, "version: 2\n")]);
	assert_eq!(
		unsupported.kind,
		ConfigErrorKind::UnsupportedVersion { version: 2 }
	);
	assert_eq!(unsupported.correction.as_deref(), Some("Use `version: 1`"));
}

#[test]
fn a_directory_config_allows_root_and_inherit() {
	let configs = load(&[
		(REPOSITORY, BASE),
		(
			"docs/source-sentry.yaml",
			"root: false\ninherit: false\nclasses: ['privacy']\n",
		),
	]);
	assert!(!configs.is_root(&path("docs")));
}

#[test]
fn a_directory_config_rejects_repository_keys() {
	assert_forbidden(&directory_error("version: 1\n"), "version");
	assert_forbidden(&directory_error("time-zone: 'UTC'\n"), "time-zone");
	assert_forbidden(
		&directory_error("define:\n  classes:\n    extra: {}\n"),
		"define",
	);
}

/// The correction for a project-wide key written elsewhere names the
/// project's config, which is the one that may set it.
#[test]
fn a_project_key_written_elsewhere_points_at_the_projects_config() {
	for (contents, correction) in [
		(
			"version: 1\n",
			"Only the project's config, .source-sentry/source-sentry.yaml, sets \
			 `version`",
		),
		(
			"time-zone: 'UTC'\n",
			"Set `time-zone` in the project's config, \
			 .source-sentry/source-sentry.yaml",
		),
		(
			"define:\n  classes:\n    extra: {}\n",
			"Declare classes and contexts under `define` in the project's config, \
			 .source-sentry/source-sentry.yaml; other configs may assign classes \
			 and add rules",
		),
	] {
		let error = directory_error(contents);
		assert_eq!(error.correction.as_deref(), Some(correction), "{contents}");
	}
}

#[test]
fn a_preset_rejects_root_inherit_version_and_time_zone() {
	for (key, value) in [
		("root", "true"),
		("inherit", "false"),
		("version", "1"),
		("time-zone", "'UTC'"),
	] {
		let error = only_error(&[
			(REPOSITORY, BASE),
			(
				".source-sentry/presets/shared.yaml",
				&format!("{key}: {value}\n"),
			),
		]);
		assert_forbidden(&error, key);
		assert_eq!(error.file, path(".source-sentry/presets/shared.yaml"));
	}
}

#[test]
fn a_paired_config_allows_only_four_keys() {
	let configs = load(&[
		(REPOSITORY, BASE),
		(".source-sentry/presets/shared.yaml", "owners: ['legal']\n"),
		(
			".source-sentry/remotes/legal.yaml",
			"imports: ['shared']\nclasses: ['privacy']\nowners: ['legal']\n\
			 schedule:\n  grace: 14\n",
		),
	]);
	assert_eq!(configs.paired_owners().collect::<Vec<_>>(), ["legal"]);
	for (key, value) in [
		("documents", "{}"),
		("rules", "{}"),
		("series", "{}"),
		("root", "true"),
		("inherit", "false"),
		("version", "1"),
		("define", "{}"),
	] {
		let error = only_error(&[
			(REPOSITORY, BASE),
			(
				".source-sentry/remotes/legal.yaml",
				&format!("{key}: {value}\n"),
			),
		]);
		assert_forbidden(&error, key);
	}
}

#[test]
fn an_unknown_key_lists_the_keys_this_kind_allows() {
	let error = directory_error("ignore: ['scratch/']\n");
	assert_eq!(
		error.kind,
		ConfigErrorKind::UnknownSetting {
			key: "ignore".to_owned()
		}
	);
	assert_eq!(error.setting.as_deref(), Some("ignore"));
	assert_eq!(
		error.correction.as_deref(),
		Some(
			"A directory config allows `root`, `inherit`, `imports`, `classes`, \
			 `owners`, `schedule`, `documents`, `rules` or `series`"
		)
	);
	let nested = directory_error("documents:\n  includes: ['*.md']\n");
	assert_eq!(nested.setting.as_deref(), Some("documents.includes"));
	assert_eq!(
		nested.correction.as_deref(),
		Some("`documents` allows `include`, `ignore` or `adapters`")
	);
	let context = only_error(&[(
		REPOSITORY,
		"version: 1\ndefine:\n  contexts:\n    staging:\n      fallback: warn\n      \
		 rule: []\n",
	)]);
	assert_eq!(
		context.setting.as_deref(),
		Some("define.contexts.staging.rule")
	);
	assert_eq!(
		context.correction.as_deref(),
		Some("`define.contexts.staging` allows `fallback` or `rules`")
	);
}

#[test]
fn an_unquoted_glob_is_an_alias() {
	let error = directory_error("documents:\n  include: [*.md]\n");
	assert_eq!(
		error.kind,
		ConfigErrorKind::UnquotedAlias {
			token: "*.md".to_owned()
		}
	);
	assert_eq!(error.correction.as_deref(), Some("Quote it: use '*.md'"));
	assert_eq!(error.setting.as_deref(), Some("documents.include"));
	assert_eq!(
		error.position,
		Some(Position {
			line: 2,
			column: 13
		})
	);
	let block = directory_error("documents:\n  ignore:\n    - *.log\n");
	assert_eq!(block.correction.as_deref(), Some("Quote it: use '*.log'"));
}

/// Outside a flow collection, `,`, `]` and `}` belong to the value; inside one,
/// they end it unless they close a bracket that the value opened.
#[test]
fn the_advice_quotes_the_whole_value() {
	for (written, value) in [
		("ignore:\n    - *a,b.md", "*a,b.md"),
		("ignore:\n    - *a[0-9].md", "*a[0-9].md"),
		("ignore:\n    - *.{md,txt}", "*.{md,txt}"),
		("ignore:\n    - *it's, a.md   # note", "*it's, a.md"),
		("ignore:\n    - *a.md\t# note", "*a.md"),
		("ignore:\n    - *a#b, c.md  ", "*a#b, c.md"),
		("ignore:\n    - 'x[y]'\n    - *a,b.md", "*a,b.md"),
		("include: ['x']\n  ignore:\n    - *a,b.md", "*a,b.md"),
		("ignore: [*a, 'b']", "*a"),
		("ignore: ['b', *it's]", "*it's"),
		("ignore: [*a[0-9].md, 'b']", "*a[0-9].md"),
		("ignore: [*.{md,txt}, 'b']", "*.{md,txt}"),
		("ignore: [\n    *a, 'b'\n  ]", "*a"),
		("ignore: [\n    'b',\n    *a ] # note", "*a"),
	] {
		let quoted = format!("'{}'", value.replace('\'', "''"));
		let error = directory_error(&format!("documents:\n  {written}\n"));
		assert_eq!(
			error.kind,
			ConfigErrorKind::UnquotedAlias {
				token: value.to_owned()
			},
			"{written}"
		);
		assert_eq!(
			error.correction,
			Some(format!("Quote it: use {quoted}")),
			"{written}"
		);

		let corrected =
			format!("documents:\n  {}\n", written.replacen(value, &quoted, 1));
		load(&[
			(REPOSITORY, BASE),
			("docs/source-sentry.yaml", corrected.as_str()),
		]);
	}
}

/// The parser's columns leave out a byte order mark before the first setting,
/// so the value is found in the same place with and without one.
#[test]
fn a_byte_order_mark_does_not_move_the_value() {
	let mark = '\u{FEFF}';
	for start in [
		String::new(),
		mark.to_string(),
		format!("{mark}{mark}"),
		format!("# Shared settings\n{mark}"),
	] {
		let line = if start.contains('#') { 2 } else { 1 };

		let alias =
			directory_error(&format!("{start}documents: {{ignore: [*a.md, 'b']}}\n"));
		assert_eq!(
			alias.kind,
			ConfigErrorKind::UnquotedAlias {
				token: "*a.md".to_owned()
			},
			"{start:?}"
		);
		assert_eq!(
			alias.correction.as_deref(),
			Some("Quote it: use '*a.md'"),
			"{start:?}"
		);
		assert_eq!(
			alias.position,
			Some(Position { line, column: 22 }),
			"{start:?}"
		);

		let version =
			only_error(&[(REPOSITORY, &format!("{start}version: 1.10\n"))]);
		assert_eq!(
			version.kind,
			ConfigErrorKind::NotWholeNumber {
				value: "1.10".to_owned()
			},
			"{start:?}"
		);
		assert_eq!(
			version.position,
			Some(Position { line, column: 1 }),
			"{start:?}"
		);
	}
}

#[test]
fn an_unquoted_exception_is_a_tag() {
	let error =
		directory_error("documents:\n  ignore:\n    - !drafts/ retained\n");
	assert_eq!(
		error.kind,
		ConfigErrorKind::UnsupportedTag {
			tag: "!drafts/".to_owned()
		}
	);
	assert_eq!(
		error.correction.as_deref(),
		Some("If the `!` belongs to the value, quote it: use '!drafts/ retained'")
	);
	let bare = directory_error("documents:\n  ignore: [!scratch/keep.md]\n");
	assert_eq!(
		bare.correction.as_deref(),
		Some("If the `!` belongs to the value, quote it: use '!scratch/keep.md'")
	);
	for (written, value) in [
		("\n    - !a b, c.md", "!a b, c.md"),
		(" [\n    !a, 'b'\n  ]", "!a"),
	] {
		let error = directory_error(&format!("documents:\n  ignore:{written}\n"));
		assert_eq!(
			error.correction,
			Some(format!(
				"If the `!` belongs to the value, quote it: use '{value}'"
			)),
			"{written}"
		);
	}
}

#[test]
fn yaml_1_1_booleans_are_rejected() {
	let error = directory_error("inherit: no\n");
	assert_eq!(
		error.kind,
		ConfigErrorKind::NonStrictBoolean {
			value: "no".to_owned()
		}
	);
	assert_eq!(error.setting.as_deref(), Some("inherit"));
	assert_eq!(error.correction.as_deref(), Some("Use `false`"));
	let yes = directory_error("root: yes\n");
	assert_eq!(yes.correction.as_deref(), Some("Use `true`"));
}

#[test]
fn a_plain_number_or_boolean_is_not_text() {
	for (written, value, setting) in [
		("owners: [123]\n", "123", "owners[0]"),
		("owners: [true]\n", "true", "owners[0]"),
		(
			"documents:\n  include: [123]\n",
			"123",
			"documents.include[0]",
		),
		("classes: [12]\n", "12", "classes[0]"),
		("imports: [2024]\n", "2024", "imports[0]"),
	] {
		let error = directory_error(written);
		assert_eq!(
			error.kind,
			ConfigErrorKind::NotText {
				value: value.to_owned()
			},
			"{written}"
		);
		assert_eq!(error.setting.as_deref(), Some(setting), "{written}");
		assert_eq!(
			error.correction,
			Some(format!("Quote it: use '{value}'")),
			"{written}"
		);
	}
	let key = directory_error(
		"series:\n  2024:\n    pattern: 'v(?P<version>[0-9]+)[.]md'\n    \
		 version-kind: integer\n    lifecycle: records-only\n",
	);
	assert_eq!(
		key.kind,
		ConfigErrorKind::NotText {
			value: "2024".to_owned()
		}
	);
	load(&[
		(REPOSITORY, BASE),
		("docs/source-sentry.yaml", "owners: ['123', 'true']\n"),
	]);
}

#[test]
fn a_quoted_number_or_boolean_is_not_one() {
	for written in ["schedule:\n  grace: '2'\n", "schedule:\n  grace: \"2\"\n"] {
		let error = directory_error(written);
		assert!(
			matches!(&error.kind, ConfigErrorKind::NotWholeNumber { .. }),
			"{written}: {error:#?}"
		);
		assert_eq!(error.setting.as_deref(), Some("schedule.grace"));
	}
	let series = directory_error(
		"series:\n  audit:\n    pattern: 'v(?P<version>[0-9]+)[.]md'\n    \
		 version-kind: integer\n    lifecycle: records-only\n    schedule:\n      \
		 grace: '2'\n",
	);
	assert!(
		matches!(&series.kind, ConfigErrorKind::NotWholeNumber { .. }),
		"{series:#?}"
	);
	assert_eq!(
		series.setting.as_deref(),
		Some("series.audit.schedule.grace")
	);
	let root = directory_error("root: 'true'\n");
	assert_eq!(
		root.kind,
		ConfigErrorKind::NonStrictBoolean {
			value: "'true'".to_owned()
		}
	);
	assert_eq!(root.setting.as_deref(), Some("root"));
	assert_eq!(
		root.correction.as_deref(),
		Some("Use `true`, without quotes")
	);
	let inherit = directory_error("inherit: \"false\"\n");
	assert_eq!(
		inherit.correction.as_deref(),
		Some("Use `false`, without quotes")
	);
	load(&[
		(REPOSITORY, BASE),
		(
			"docs/source-sentry.yaml",
			"root: true\nschedule:\n  grace: 2\n",
		),
	]);
}

#[test]
fn explicit_scalar_tags_take_precedence_over_quoting_in_configs() {
	let configs = load(&[
		(
			REPOSITORY,
			"version: !!int '1'\nowners: [!!str 12, !!str yes]\n\
			 define: {contexts: {default: {fallback: !!str warn}}}\n",
		),
		(
			"docs/source-sentry.yaml",
			"root: !!bool 'true'\nschedule: {grace: !!int '2', cadence: !!null 'null'}\n",
		),
	]);
	let docs = path("docs");
	let defaults = configs.settings(&docs).defaults;
	assert_eq!(configs.version().value, 1);
	assert!(configs.is_root(&docs));
	assert_eq!(defaults.owners.unwrap().value, ["12", "yes"]);
	assert_eq!(defaults.grace.unwrap().value, 2);
	assert_eq!(defaults.cadence.unwrap().value, None);
	assert_eq!(
		configs.contexts()["default"].context.fallback,
		Outcome::Warn
	);
}

#[test]
fn enum_fields_check_the_resolved_type_of_explicitly_tagged_scalars() {
	for (yaml, setting) in [
		(
			"define: {contexts: {default: {fallback: !!int 'warn'}}}",
			"define.contexts.default.fallback",
		),
		(
			"define: {contexts: {default: {fallback: warn, rules: [{facts: [!!bool 'stale'], outcome: fail}]}}}",
			"define.contexts.default.rules[0].facts[0]",
		),
		(
			"rules: {default: [{facts: [stale], outcome: !!null 'fail'}]}",
			"rules.default[0].outcome",
		),
		(
			"documents: {adapters: [{match: '*.md', adapter: !!int 'opaque'}]}",
			"documents.adapters[0].adapter",
		),
		(
			"series: {audit: {pattern: 'v(?P<version>[0-9]+)[.]md', version-kind: !!float 'integer', lifecycle: living}}",
			"series.audit.version-kind",
		),
	] {
		let error = only_error(&[(REPOSITORY, &format!("version: 1\n{yaml}\n"))]);
		assert_eq!(error.setting.as_deref(), Some(setting), "{error:?}");
	}
}

#[test]
fn enum_fields_accept_explicit_text_and_existing_mapping_forms() {
	for fallback in ["!!str warn", "!!binary d2Fybg==", "{warn: null}"] {
		let configs = load(&[(
			REPOSITORY,
			&format!(
				"version: 1\ndefine: {{contexts: {{default: {{fallback: {fallback}}}}}}}\n"
			),
		)]);
		assert_eq!(
			configs.contexts()["default"].context.fallback,
			Outcome::Warn
		);
	}
}

#[test]
fn invalid_enum_scalars_suggest_accepted_names() {
	let fallback = only_error(&[(
		REPOSITORY,
		"version: 1\ndefine: {contexts: {default: {fallback: 1}}}\n",
	)]);
	assert_eq!(
		fallback.correction.as_deref(),
		Some("Use `pass`, `notice`, `warn` or `fail`")
	);

	let adapter =
		directory_error("documents: {adapters: [{match: '*.md', adapter: 12}]}\n");
	assert_eq!(
		adapter.correction.as_deref(),
		Some("Use `md-utf8` or `opaque`")
	);

	let fact =
		directory_error("rules: {default: [{facts: [true], outcome: fail}]}\n");
	let correction = fact.correction.unwrap();
	assert!(correction.contains("`stale`"), "{correction}");
	assert!(!correction.contains("`fresh`"), "{correction}");
}

#[test]
fn a_version_is_a_whole_number() {
	for written in ["1.10", "'1'", "-1"] {
		let error = only_error(&[(REPOSITORY, &format!("version: {written}\n"))]);
		assert!(
			matches!(&error.kind, ConfigErrorKind::NotWholeNumber { .. }),
			"{written}: {error:#?}"
		);
		assert_eq!(error.setting.as_deref(), Some("version"));
	}
	let float = only_error(&[(REPOSITORY, "version: 1.10\n")]);
	assert_eq!(
		float.kind,
		ConfigErrorKind::NotWholeNumber {
			value: "1.10".to_owned()
		}
	);
	let grace = directory_error("schedule:\n  grace: 1.5\n");
	assert_eq!(grace.setting.as_deref(), Some("schedule.grace"));
	assert_eq!(
		grace.kind,
		ConfigErrorKind::NotWholeNumber {
			value: "1.5".to_owned()
		}
	);
}

#[test]
fn legacy_booleans_in_text_fields_must_be_quoted() {
	for spelling in ["yes", "NO", "On", "off", "Y", "n"] {
		let error = directory_error(&format!("owners: [legal, {spelling}]\n"));
		assert_eq!(error.setting.as_deref(), Some("owners[1]"));
		assert_eq!(
			error.correction,
			Some(format!("Quote it: use '{spelling}'"))
		);
	}

	load(&[
		(REPOSITORY, BASE),
		(
			"docs/source-sentry.yaml",
			"# yes\nroot: true\nowners: ['yes', \"On\", turn-off, !!str no]\n",
		),
	]);
}

#[test]
fn duplicate_keys_merge_keys_and_documents_are_rejected() {
	let duplicate = directory_error("owners: ['a']\nowners: ['b']\n");
	assert_eq!(
		duplicate.kind,
		ConfigErrorKind::DuplicateKey {
			key: "owners".to_owned()
		}
	);
	let merge = directory_error(
		"schedule: &shared\n  grace: 1\ndocuments:\n  <<: *shared\n",
	);
	assert_eq!(merge.kind, ConfigErrorKind::MergeKey);
	let documents = directory_error("owners: ['a']\n---\nowners: ['b']\n");
	assert_eq!(documents.kind, ConfigErrorKind::MultipleDocuments);
}

#[test]
fn quoting_avoids_every_hazard() {
	let configs = load(&[
		(REPOSITORY, BASE),
		(
			"docs/source-sentry.yaml",
			"inherit: false\ndocuments:\n  include: ['*.md']\n  ignore:\n    - 'scratch/'\n    \
			 - '!scratch/keep.md'\n    - |-\n      *.log\n",
		),
	]);
	let docs = configs.settings(&path("docs"));
	let ignores: Vec<&str> = docs
		.ignore
		.iter()
		.map(|ignore| ignore.value.as_str())
		.collect();
	assert_eq!(ignores, ["scratch/", "!scratch/keep.md", "*.log"]);
}

#[test]
fn an_empty_value_is_rejected_but_an_empty_file_is_not() {
	let error = directory_error("classes:\n");
	assert_eq!(error.kind, ConfigErrorKind::EmptyValue);
	assert_eq!(error.setting.as_deref(), Some("classes"));
	let nested = directory_error("documents:\n  ignore: ~\n");
	assert_eq!(nested.setting.as_deref(), Some("documents.ignore"));
	load(&[(REPOSITORY, BASE), ("docs/source-sentry.yaml", "")]);
	load(&[
		(REPOSITORY, BASE),
		("docs/source-sentry.yaml", "# Nothing yet.\n"),
	]);
}

#[test]
fn an_empty_value_in_scoped_rules_is_rejected() {
	for value in ["", " ~", " null", " !!null ''"] {
		let context = repository_error(&format!("rules:\n  default:{value}\n"));
		assert_eq!(context.kind, ConfigErrorKind::EmptyValue, "{value}");
		assert_eq!(context.setting.as_deref(), Some("rules.default"));

		let classes = repository_error(&format!(
			"rules:\n  default:\n    - facts: ['stale']\n      outcome: pass\n      \
			 classes:{value}\n"
		));
		assert_eq!(classes.kind, ConfigErrorKind::EmptyValue, "{value}");
		assert_eq!(classes.setting.as_deref(), Some("rules.default[0].classes"));
		assert_eq!(
			classes.correction.as_deref(),
			Some(
				"List the classes the rule applies to, or remove `classes` to apply \
				 the rule to every document"
			)
		);
	}
}

#[test]
fn an_empty_classes_value_in_a_defined_context_is_rejected() {
	let written = "version: 1\ndefine:\n  contexts:\n    production:\n      \
	               fallback: warn\n      rules:\n        - facts: ['stale']\n          \
	               outcome: pass\n        - classes:\n          facts: ['stale']\n          \
	               outcome: pass\n";
	let error = only_error(&[(REPOSITORY, written)]);

	assert_eq!(error.kind, ConfigErrorKind::EmptyValue);
	assert_eq!(
		error.setting.as_deref(),
		Some("define.contexts.production.rules[1].classes")
	);
}

#[test]
fn an_empty_list_is_a_value_in_rules() {
	load(&[(
		REPOSITORY,
		"version: 1\ndefine: {contexts: {production: {fallback: warn, rules: \
		 [{classes: [], facts: ['stale'], outcome: pass}]}}}\nrules: {default: [], \
		 production: [{classes: [], facts: ['stale'], outcome: pass}]}\n",
	)]);
}

#[test]
fn errors_inside_model_types_name_the_full_setting() {
	let error = directory_error(
		"rules:\n  production:\n    - facts: ['stale', 'bogus']\n      outcome: warn\n",
	);
	assert_eq!(
		error.setting.as_deref(),
		Some("rules.production[0].facts[1]")
	);
	let context = repository_error(
		"rules:\n  production:\n    - facts: ['stale']\n      outcome: block\n",
	);
	assert_eq!(
		context.setting.as_deref(),
		Some("rules.production[0].outcome")
	);
	assert_eq!(
		context.correction.as_deref(),
		Some("Use `pass`, `notice`, `warn` or `fail`")
	);
	let adapter = directory_error(
		"documents:\n  adapters:\n    - match: '*.rst'\n      adapter: markdown\n",
	);
	assert_eq!(
		adapter.setting.as_deref(),
		Some("documents.adapters[0].adapter")
	);
	assert_eq!(
		adapter.correction.as_deref(),
		Some("Use `md-utf8` or `opaque`")
	);
}

#[test]
fn explicitly_empty_grace_is_invalid() {
	for written in ["schedule: {grace: null}\n", "schedule:\n  grace:\n"] {
		let error = directory_error(written);
		assert_eq!(error.setting.as_deref(), Some("schedule.grace"));
		assert_eq!(error.kind, ConfigErrorKind::EmptyValue);
	}

	let error = directory_error(
		"series:\n  audit:\n    pattern: '(?P<version>\\d+)\\.md'\n    \
		 version-kind: integer\n    lifecycle: records-only\n    schedule: {grace: ~}\n",
	);
	assert_eq!(
		error.setting.as_deref(),
		Some("series.audit.schedule.grace")
	);
	assert_eq!(error.kind, ConfigErrorKind::EmptyValue);
}

#[test]
fn context_rule_errors_name_the_written_field_path() {
	for (rule, field) in [
		("{facts: [true], outcome: fail}", "facts[0]"),
		(
			"{classes: [1], facts: [stale], outcome: fail}",
			"classes[0]",
		),
		("{facts: [stale], outcome: true}", "outcome"),
	] {
		let written = format!(
			"version: 1\ndefine: {{contexts: {{value: {{fallback: warn, rules: [{rule}]}}}}}}\n"
		);
		let error = only_error(&[(REPOSITORY, &written)]);
		assert_eq!(
			error.setting,
			Some(format!("define.contexts.value.rules[0].{field}"))
		);
	}
}

#[test]
fn the_time_zone_is_an_exact_iana_name() {
	let number = repository_error("time-zone: 1\n");
	assert_eq!(number.setting.as_deref(), Some("time-zone"));
	assert_eq!(
		number.correction.as_deref(),
		Some("Use an IANA name in quotes, such as 'Europe/Madrid'")
	);
	let empty = repository_error("time-zone: ''\n");
	assert_eq!(empty.kind, ConfigErrorKind::EmptyValue);
	// The zone itself is the schedule module's to validate.
	for name in ["Mars/Olympus", "europe/madrid", "+01:00"] {
		let error = repository_error(&format!("time-zone: '{name}'\n"));
		assert_eq!(error.setting.as_deref(), Some("time-zone"));
		assert!(matches!(
			error.kind,
			ConfigErrorKind::InvalidTimeZone { .. }
		));
	}
}

#[test]
fn a_file_that_is_not_utf8_is_rejected() {
	let snapshot = super::snapshot(&[(REPOSITORY, BASE)])
		.with_file("docs/source-sentry.yaml", &[0xff, 0xfe, b'a']);
	let Err(crate::config::LoadError::Invalid(errors)) =
		crate::config::ConfigSet::load(&snapshot)
	else {
		panic!("expected an error");
	};
	assert_eq!(errors.len(), 1);
	assert_eq!(errors[0].kind, ConfigErrorKind::NotUtf8);
}

#[test]
fn names_follow_kebab_case() {
	let context = repository_error("rules:\n  Production: []\n");
	assert_eq!(
		context.kind,
		ConfigErrorKind::InvalidName {
			name: "Production".to_owned(),
			what: "context name",
		}
	);
	assert_eq!(
		context.correction.as_deref(),
		Some("Use lowercase kebab-case, such as 'production'")
	);
	let class = directory_error("classes: ['Internal Docs']\n");
	assert_eq!(class.setting.as_deref(), Some("classes[0]"));
	assert_eq!(
		class.correction.as_deref(),
		Some("Use lowercase kebab-case, such as 'internal-docs'")
	);
	let series = directory_error(
		"series:\n  Daily_Logs:\n    pattern: '(?P<version>\\d+)\\.md'\n    version-kind: integer\n    \
		 lifecycle: living\n",
	);
	assert_eq!(series.setting.as_deref(), Some("series.Daily_Logs"));
	let owner = directory_error("owners: ['  ']\n");
	assert_eq!(owner.setting.as_deref(), Some("owners[0]"));
}

/// An owner is a label of any characters but control characters, which paths
/// and reviewer names cannot hold either.
#[test]
fn owners_hold_no_control_characters() {
	for (written, name, shown) in [
		(r"ops\nforged", "ops\nforged", r"ops\nforged"),
		(r"\e[31mops", "\u{1b}[31mops", r"\u{1b}[31mops"),
		(r"ops\t", "ops\t", r"ops\t"),
	] {
		let error =
			directory_error(&format!("owners: ['équipe 1', \"{written}\"]\n"));

		assert_eq!(error.setting.as_deref(), Some("owners[1]"));
		assert_eq!(
			error.kind,
			ConfigErrorKind::InvalidName {
				name: name.to_owned(),
				what: "owner identifier",
			}
		);
		assert!(
			error.to_string().ends_with(&format!(
				"`{shown}` is not a valid owner identifier. Remove its control \
				 characters, such as line breaks and tabs"
			)),
			"{error}"
		);
	}
}

#[test]
fn path_patterns_are_checked_where_they_are_written() {
	let negated_include = directory_error("documents:\n  include: ['!*.md']\n");
	assert!(matches!(
		negated_include.kind,
		ConfigErrorKind::InvalidPattern { .. }
	));
	assert_eq!(
		negated_include.setting.as_deref(),
		Some("documents.include[0]")
	);
	assert_eq!(
		negated_include.correction.as_deref(),
		Some("To exclude these paths, add '*.md' to `documents.ignore`")
	);
	let negated_adapter = directory_error(
		"documents:\n  adapters:\n    - match: '!*.md'\n      adapter: opaque\n",
	);
	assert_eq!(
		negated_adapter.setting.as_deref(),
		Some("documents.adapters[0].match")
	);
	let comment = directory_error("documents:\n  ignore: ['#notes.md']\n");
	assert_eq!(
		comment.correction.as_deref(),
		Some("Use '\\#notes.md' to match a literal `#`")
	);
	let unclosed = directory_error("documents:\n  ignore: ['[ab']\n");
	assert!(matches!(
		unclosed.kind,
		ConfigErrorKind::InvalidPattern { .. }
	));
	let empty = directory_error("documents:\n  ignore: ['']\n");
	assert!(matches!(empty.kind, ConfigErrorKind::InvalidPattern { .. }));
	let missing =
		directory_error("documents:\n  adapters:\n    - adapter: opaque\n");
	assert_eq!(
		missing.kind,
		ConfigErrorKind::MissingSetting {
			key: "match".to_owned()
		}
	);
}

#[test]
fn series_patterns_need_a_version_group() {
	let series = |pattern: &str| {
		directory_error(&format!(
			"series:\n  logs:\n    pattern: '{pattern}'\n    version-kind: integer\n    \
			 lifecycle: records-only\n"
		))
	};
	let unnamed = series("log-(\\d+)\\.md");
	assert!(matches!(
		unnamed.kind,
		ConfigErrorKind::InvalidSeriesPattern { .. }
	));
	assert_eq!(unnamed.setting.as_deref(), Some("series.logs.pattern"));
	assert!(unnamed.correction.is_some());
	let invalid = series("log-(?P<version>\\d+");
	assert!(matches!(
		invalid.kind,
		ConfigErrorKind::InvalidSeriesPattern { .. }
	));
	let missing = directory_error(
		"series:\n  logs:\n    pattern: '(?P<version>\\d+)\\.md'\n    lifecycle: living\n",
	);
	assert_eq!(
		missing.kind,
		ConfigErrorKind::MissingSetting {
			key: "version-kind".to_owned()
		}
	);
	assert_eq!(missing.setting.as_deref(), Some("series.logs.version-kind"));
}

#[test]
fn every_error_in_a_file_is_reported() {
	let found = errors(&[
		(REPOSITORY, BASE),
		(
			"docs/source-sentry.yaml",
			"version: 1\nclasses:\nowners: ['  ']\ndocuments:\n  ignore: ['']\n",
		),
	]);
	let settings: Vec<_> = found
		.iter()
		.filter_map(|error| error.setting.as_deref())
		.collect();
	assert_eq!(
		settings,
		["version", "classes", "owners[0]", "documents.ignore[0]"]
	);
}

#[test]
fn an_error_renders_everything_needed_to_fix_it() {
	let error = directory_error("documents:\n  include: [*.md]\n");
	assert_eq!(
		error.to_string(),
		"docs/source-sentry.yaml:2:13: `documents.include`: YAML read `*.md` as an \
		 alias, because it starts with `*`. Quote it: use '*.md'"
	);
	assert_eq!(ConfigKind::Paired.to_string(), "paired config");
}
