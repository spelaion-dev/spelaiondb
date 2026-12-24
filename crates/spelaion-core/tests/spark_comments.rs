//! What the guard asks before a statement behind Spark's nested block comments (SDB-714), whose
//! end a reading without them puts elsewhere. Each script was given to the parsers of Spark
//! 3.5.10 and 4.3.0.

use spelaion_config::Safeguards;
use spelaion_core::{Risk, check_script, check_session_setup, script_risks};

fn risks(engine: &str, script: &str) -> Vec<Risk> {
    risks_under(engine, script, &Safeguards::default())
}

fn risks_under(engine: &str, script: &str, safeguards: &Safeguards) -> Vec<Risk> {
    let dialect = spelaion_dialect::for_engine(engine).unwrap();
    script_risks(dialect.as_ref(), script, safeguards)
        .into_iter()
        .map(|risky| risky.risk)
        .collect()
}

#[test]
fn a_statement_behind_a_nested_comment_asks_on_spark_and_kyuubi() {
    let _turn = crate::serial::file_turn(module_path!());
    for engine in ["spark", "kyuubi"] {
        for (script, risk) in [
            ("/* /* */ ' */ drop table t", Risk::Drop),
            ("-- x\n/* a /* b */ c */ drop table t", Risk::Drop),
            ("/*/*/ ' */ */ drop table t", Risk::Drop),
            // A hint inside a comment opens nothing.
            ("/* /*+ */ drop table t -- */ select 1", Risk::Drop),
            ("select 1 /* /* ' */ */ ; drop table t; --'", Risk::Drop),
            ("/* /* */ ' */ delete from t", Risk::DeleteAll),
            // The WHERE is in the comment.
            (
                "update t set a = 1 /* /* */ where id = 1 */",
                Risk::UpdateAll,
            ),
            (
                "/* /* */ ' */ insert overwrite table t select 1",
                Risk::Truncate,
            ),
        ] {
            assert_eq!(risks(engine, script), [risk], "{engine}: {script:?}");
        }
        for quiet in [
            "/* a /* b */ c */ select 1",
            "/* drop table a; */ select 1",
            "/* drop table a; -- /*\n */ select '/* drop' -- drop table b",
            "-- /* drop table a\nselect /*+ broadcast(a) */ 1; select 2 /* /* */ */",
            // The other versions read an open string or nothing.
            "/* /* */ ' */ select 1",
        ] {
            assert_eq!(risks(engine, quiet), [], "{engine}: {quiet:?}");
        }
    }
}

/// SDB-721: where another Spark version ends the comment elsewhere, and runs what is one here.
#[test]
fn a_statement_another_spark_version_would_run_asks() {
    let _turn = crate::serial::file_turn(module_path!());
    let production = Safeguards {
        confirm_data_changes: true,
        ..Safeguards::default()
    };
    let every_run = Safeguards {
        confirm_execution: true,
        ..Safeguards::default()
    };
    for engine in ["spark", "kyuubi"] {
        for script in [
            // Spark 3.0 and older end it at the first close.
            "/* /* */ drop table t -- */ select 1",
            "/* a /* b */ delete from t -- */ select 1",
            "/* /* */ insert overwrite table t select 1 -- */ select 1",
            "select 1 /* /* */ ; drop table t -- */",
            "/*/*/ truncate table t -- */ */ select 1",
            // The WHERE is a comment there.
            "delete from t /* /* */ -- */ where id = 1",
            // Spark's master opens a comment at the inner `/*+`, and ends it later.
            "/* /*+ */ select 1 -- */ drop table t",
            // The comment touches a string or a quoted name (SDB-723).
            "select 'a'/* /*+ */ -- */ ; drop table t",
            "select \"a\"/* /*+ */ -- */ ; drop table t",
            "select `a`/* /*+ */ -- */ ; drop table t",
            "select 'a'/* b */'c'/* /*+ */ -- */ ; drop table t",
            "select 'a'/* /* */ ; drop table t -- */",
        ] {
            for safeguards in [Safeguards::default(), production, every_run] {
                assert_eq!(
                    risks_under(engine, script, &safeguards),
                    [Risk::OtherCommentEnd],
                    "{engine}: {script:?}"
                );
            }
            let dialect = spelaion_dialect::for_engine(engine).unwrap();
            assert!(
                check_script(dialect.as_ref(), script, &Safeguards::default(), false).is_err(),
                "{engine}: {script:?} ran unasked"
            );
            // Only the statement that holds it.
            assert_eq!(
                risks(engine, &format!("select 0; {script}\n; select 2")),
                [Risk::OtherCommentEnd],
                "{engine}: {script:?}"
            );
        }
        // A data change asks where the type confirms them, however it is hidden.
        let hidden = "/* /* */ insert into t select 1 -- */ select 1";
        assert_eq!(risks(engine, hidden), []);
        assert_eq!(
            risks_under(engine, hidden, &production),
            [Risk::OtherCommentEnd]
        );
        let written = "/* /* */ select 1 -- */ insert into t select 1";
        assert_eq!(risks(engine, written), []);
        assert_eq!(
            risks_under(engine, written, &production),
            [Risk::DataChange]
        );
        // Worse in the other version than the data change read here.
        assert_eq!(
            risks_under(
                engine,
                "/* /* */ drop table t -- */ insert into t select 1",
                &production
            ),
            [Risk::OtherCommentEnd]
        );
        // Asked for what it is here already.
        assert_eq!(
            risks(engine, "/* /* */ delete from a -- */ drop table t"),
            [Risk::Drop]
        );
        assert_eq!(
            risks_under(engine, "/* a /* b */ */ select 1", &every_run),
            [Risk::Execution]
        );
        // Ordinary comments ask nothing on Production either.
        for quiet in [
            "/* drop table a; */ select 1 -- insert",
            "select /*+ broadcast(a) */ 1 /* insert */",
            // A comment that touches a string, and one written in a string.
            "select 'a'/* drop table t */ -- insert",
            "select 'a /* /*+ */ -- */ ; drop table t'",
        ] {
            assert_eq!(
                risks_under(engine, quiet, &production),
                [],
                "{engine}: {quiet:?}"
            );
        }
    }
}

/// Nobody is asked before a session setup, so where it is restricted every version's reading
/// must pass.
#[test]
fn a_restricted_setup_passes_only_as_every_spark_version_reads_it() {
    let _turn = crate::serial::file_turn(module_path!());
    for engine in ["spark", "kyuubi"] {
        let dialect = spelaion_dialect::for_engine(engine).unwrap();
        let check =
            |setup: &str| check_session_setup(dialect.as_ref(), engine, setup, true).is_ok();
        for refused in [
            "/* /* */ drop table t -- */ select 1",
            "/* /* */ select 1 -- */ drop table t",
            "/* /*+ */ select 1 -- */ drop table t",
            // The comment touches a string (SDB-723).
            "select 'a'/* /*+ */ -- */ ; drop table t",
        ] {
            assert!(!check(refused), "{engine}: {refused:?}");
        }
        assert!(check("/* setup; */ select 1 -- done"), "{engine}");
    }
}

/// Hive's and Impala's lexers end a comment at its first `*/`.
#[test]
fn a_comment_ends_at_its_first_close_on_hive_and_impala() {
    let _turn = crate::serial::file_turn(module_path!());
    for engine in ["hive", "impala"] {
        assert_eq!(
            risks(engine, "/* /* */ drop table t -- */ select 1"),
            [Risk::Drop],
            "{engine}"
        );
    }
}
