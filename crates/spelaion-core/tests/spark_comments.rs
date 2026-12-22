//! What the guard asks before a statement behind Spark's nested block comments (SDB-714), whose
//! end a reading without them puts elsewhere. Each script was given to the parsers of Spark
//! 3.5.10 and 4.3.0.

use spelaion_config::Safeguards;
use spelaion_core::{Risk, script_risks};

fn risks(engine: &str, script: &str) -> Vec<Risk> {
    let dialect = spelaion_dialect::for_engine(engine).unwrap();
    script_risks(dialect.as_ref(), script, &Safeguards::default())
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
            "/* /* */ drop table t -- */ select 1",
            "/* a /* b */ c */ select 1",
        ] {
            assert_eq!(risks(engine, quiet), [], "{engine}: {quiet:?}");
        }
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
