//! A new schema from the explorer's form (SDB-698, ADR-117): a database on MySQL and MariaDB,
//! with a character set and a collation from the server's own lists; a schema on PostgreSQL,
//! with an owner among the server's roles. The form says what it wants; the core reads the lists
//! again, checks the choices against them and writes the statement with the engine's quoting.
//! The dialog shows that statement, and Apply runs it only as shown: never on a read-only
//! connection, confirmed where the connection's type asks, and recorded in the history.
//! Other engines keep ADR-026's template in the editor.

use futures_util::StreamExt;
use spelaion_config::Safeguards;
use spelaion_driver_api::{Dialect, TransactionState, Value};

use super::ObjectError;
use super::alter::{AlterationPlan, Step};
use crate::generate::short_rows;
use crate::history::{HistoryScope, QueryHistory};
use crate::session::{CoreEvent, Session};

/// How "New schema" works on an engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewSchemaForm {
    /// MySQL and MariaDB: a database, with its character set and collation.
    Database,
    /// PostgreSQL: a schema, with its owner.
    Schema,
    /// Every other engine: the statement opens in the editor (ADR-026).
    Template,
}

/// Which form "New schema" opens on this dialect.
pub fn new_schema_form(dialect: &dyn Dialect) -> NewSchemaForm {
    if !dialect.is_sql() {
        return NewSchemaForm::Template;
    }
    match dialect.name() {
        "mysql" => NewSchemaForm::Database,
        "postgres" => NewSchemaForm::Schema,
        _ => NewSchemaForm::Template,
    }
}

/// A character set the server has (`information_schema.CHARACTER_SETS`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharacterSet {
    pub name: String,
    pub description: String,
    /// The collation a database of this character set gets when it names none.
    pub default_collation: String,
}

/// A collation the server has, and the character set it is of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collation {
    pub name: String,
    pub charset: String,
}

/// What the form offers, as the server lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NewSchemaChoices {
    Database {
        charsets: Vec<CharacterSet>,
        collations: Vec<Collation>,
        /// The server's (`@@character_set_server`), when it is in the list.
        default_charset: Option<String>,
        /// The server's (`@@collation_server`), when it is in the list.
        default_collation: Option<String>,
    },
    Schema {
        /// The roles that may own it, without PostgreSQL's own `pg_*` ones.
        owners: Vec<String>,
        /// Who owns it when the form names no one: the session's user.
        current_owner: Option<String>,
    },
}

/// What the form asks for. An empty text is the same as none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewSchema {
    pub name: String,
    pub charset: Option<String>,
    pub collation: Option<String>,
    pub owner: Option<String>,
}

fn failed(message: String) -> ObjectError {
    ObjectError::Failed {
        index: 1,
        total: 1,
        message,
    }
}

fn cell(row: &[Value], index: usize) -> String {
    match row.get(index) {
        Some(Value::Text(text) | Value::Decimal(text) | Value::Native(text)) => text.clone(),
        Some(Value::Bytes(bytes)) => String::from_utf8_lossy(bytes).into_owned(),
        Some(Value::Int(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// The rows of a catalog read, or none when the server cannot answer it (an engine of the
/// MySQL or PostgreSQL family without that table): the form then offers less.
async fn rows(session: &Session, sql: &str) -> Vec<Vec<Value>> {
    match short_rows(session, sql, true).await {
        Ok((_, rows)) => rows,
        Err(_) => Vec::new(),
    }
}

/// The lists and defaults the form offers on this session's server.
pub async fn new_schema_choices(session: &Session) -> Result<NewSchemaChoices, ObjectError> {
    match new_schema_form(session.dialect().as_ref()) {
        NewSchemaForm::Database => Ok(database_choices(session).await),
        NewSchemaForm::Schema => Ok(schema_choices(session).await),
        NewSchemaForm::Template => Err(ObjectError::Unsupported(
            "this engine has no form for a new schema: its statement opens in the editor".into(),
        )),
    }
}

async fn database_choices(session: &Session) -> NewSchemaChoices {
    let mut charsets: Vec<CharacterSet> = rows(
        session,
        "SELECT CHARACTER_SET_NAME, DESCRIPTION, DEFAULT_COLLATE_NAME \
         FROM information_schema.CHARACTER_SETS ORDER BY CHARACTER_SET_NAME",
    )
    .await
    .iter()
    .map(|row| CharacterSet {
        name: cell(row, 0),
        description: cell(row, 1),
        default_collation: cell(row, 2),
    })
    .filter(|c| !c.name.is_empty())
    .collect();
    // MariaDB 10.10 and later name a collation that serves several character sets (`uca1400_…`)
    // by its full name only in this table; MySQL's has no such column.
    let mut listed = rows(
        session,
        "SELECT FULL_COLLATION_NAME, CHARACTER_SET_NAME \
         FROM information_schema.COLLATION_CHARACTER_SET_APPLICABILITY \
         ORDER BY CHARACTER_SET_NAME, FULL_COLLATION_NAME",
    )
    .await;
    if listed.is_empty() {
        listed = rows(
            session,
            "SELECT COLLATION_NAME, CHARACTER_SET_NAME FROM information_schema.COLLATIONS \
             WHERE CHARACTER_SET_NAME IS NOT NULL ORDER BY CHARACTER_SET_NAME, COLLATION_NAME",
        )
        .await;
    }
    let collations: Vec<Collation> = listed
        .iter()
        .map(|row| Collation {
            name: cell(row, 0),
            charset: cell(row, 1),
        })
        .filter(|c| !c.name.is_empty() && !c.charset.is_empty())
        .collect();
    // MariaDB 11.2 and later give some character sets another default collation than the
    // catalog's (`utf8mb4=utf8mb4_uca1400_ai_ci`): the one a database gets is that one.
    let overrides = rows(session, "SELECT @@character_set_collations").await;
    if let Some(row) = overrides.first() {
        for pair in cell(row, 0).split(',') {
            if let Some((charset, collation)) = pair.trim().split_once('=') {
                let (charset, collation) = (charset.trim(), collation.trim());
                let known = collations
                    .iter()
                    .any(|c| c.name == collation && c.charset == charset);
                if let Some(set) = charsets.iter_mut().find(|c| c.name == charset)
                    && known
                {
                    set.default_collation = collation.to_string();
                }
            }
        }
    }
    let server = rows(session, "SELECT @@character_set_server, @@collation_server").await;
    let (charset, collation) = server
        .first()
        .map(|row| (cell(row, 0), cell(row, 1)))
        .unwrap_or_default();
    let default_charset = charsets
        .iter()
        .any(|c| c.name == charset)
        .then_some(charset.clone());
    let default_collation = (default_charset.is_some()
        && collations
            .iter()
            .any(|c| c.name == collation && c.charset == charset))
    .then_some(collation);
    NewSchemaChoices::Database {
        charsets,
        collations,
        default_charset,
        default_collation,
    }
}

async fn schema_choices(session: &Session) -> NewSchemaChoices {
    let owners = rows(
        session,
        "SELECT rolname FROM pg_catalog.pg_roles WHERE rolname NOT LIKE 'pg\\_%' ORDER BY rolname",
    )
    .await
    .iter()
    .map(|row| cell(row, 0))
    .filter(|name| !name.is_empty())
    .collect();
    let current_owner = rows(session, "SELECT current_user")
        .await
        .first()
        .map(|row| cell(row, 0))
        .filter(|name| !name.is_empty());
    NewSchemaChoices::Schema {
        owners,
        current_owner,
    }
}

/// A text of the form: trimmed, none when empty.
fn chosen(text: &Option<String>) -> Option<&str> {
    text.as_deref().map(str::trim).filter(|t| !t.is_empty())
}

/// A character set or collation written as it is, unquoted: only one the server listed, and only
/// letters, digits and `_`, as every name the servers have.
fn plain(name: &str) -> Result<&str, ObjectError> {
    if name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        Ok(name)
    } else {
        Err(ObjectError::Unsupported(format!(
            "{name} is not a name the server could have listed"
        )))
    }
}

/// The statement the form would run, checked against the server's lists in `choices`.
pub fn new_schema_plan(
    dialect: &dyn Dialect,
    choices: &NewSchemaChoices,
    request: &NewSchema,
) -> Result<AlterationPlan, ObjectError> {
    let name = request.name.trim();
    if name.is_empty() {
        return Err(ObjectError::NoName);
    }
    if name.chars().any(char::is_control) {
        return Err(ObjectError::Unsupported(
            "a name cannot hold control characters".into(),
        ));
    }
    let quoted = dialect.quote_identifier(name);
    let statement = match choices {
        NewSchemaChoices::Database {
            charsets,
            collations,
            ..
        } => {
            if chosen(&request.owner).is_some() {
                return Err(ObjectError::Unsupported(
                    "a database on this engine has no owner".into(),
                ));
            }
            let charset = match chosen(&request.charset) {
                None => None,
                Some(name) => Some(
                    charsets
                        .iter()
                        .find(|c| c.name == name)
                        .ok_or_else(|| {
                            ObjectError::Unsupported(format!(
                                "the server has no character set {name}"
                            ))
                        })?
                        .name
                        .as_str(),
                ),
            };
            let collation = match chosen(&request.collation) {
                None => None,
                Some(name) => Some(
                    collations
                        .iter()
                        .find(|c| c.name == name && charset.is_none_or(|set| c.charset == set))
                        .ok_or_else(|| {
                            ObjectError::Unsupported(match charset {
                                Some(set) => {
                                    format!("{name} is not a collation of character set {set}")
                                }
                                None => format!("the server has no collation {name}"),
                            })
                        })?,
                ),
            };
            // A collation alone names its character set: both are written.
            let charset = charset.or(collation.map(|c| c.charset.as_str()));
            let mut statement = format!("CREATE DATABASE {quoted}");
            if let Some(set) = charset {
                statement.push_str(" CHARACTER SET ");
                statement.push_str(plain(set)?);
            }
            if let Some(collation) = collation {
                statement.push_str(" COLLATE ");
                statement.push_str(plain(&collation.name)?);
            }
            statement
        }
        NewSchemaChoices::Schema { owners, .. } => {
            if chosen(&request.charset).is_some() || chosen(&request.collation).is_some() {
                return Err(ObjectError::Unsupported(
                    "a schema has no character set or collation of its own".into(),
                ));
            }
            match chosen(&request.owner) {
                None => format!("CREATE SCHEMA {quoted}"),
                Some(owner) => {
                    if !owners.iter().any(|o| o == owner) {
                        return Err(ObjectError::Unsupported(format!(
                            "the server has no role {owner}"
                        )));
                    }
                    format!(
                        "CREATE SCHEMA {quoted} AUTHORIZATION {}",
                        dialect.quote_identifier(owner)
                    )
                }
            }
        }
    };
    Ok(AlterationPlan {
        before: Vec::new(),
        steps: vec![Step::Run(statement)],
        after: Vec::new(),
        begin: None,
        note: None,
        rebuild: false,
    })
}

/// The form's statement on this session's server: its lists are read again first.
pub async fn preview_new_schema(
    session: &Session,
    request: &NewSchema,
) -> Result<AlterationPlan, ObjectError> {
    let choices = new_schema_choices(session).await?;
    new_schema_plan(session.dialect().as_ref(), &choices, request)
}

/// Creates the schema of the form, only as the script `shown` the user was shown, on the
/// explorer's session: refused on a read-only connection or session and while a transaction is
/// open there, confirmed where the connection's safeguards ask, and recorded in `history` as a
/// statement the user ran.
#[allow(clippy::too_many_arguments)]
pub async fn apply_new_schema(
    session: &Session,
    request: &NewSchema,
    shown: &str,
    read_only: bool,
    safeguards: &Safeguards,
    confirmed: bool,
    history: Option<(&QueryHistory, HistoryScope)>,
) -> Result<(), ObjectError> {
    if read_only {
        return Err(ObjectError::ReadOnly);
    }
    let dialect = session.dialect();
    let plan = preview_new_schema(session, request).await?;
    if plan.script() != shown {
        return Err(ObjectError::Changed);
    }
    if !confirmed && !plan.risks(dialect.as_ref(), safeguards).is_empty() {
        return Err(ObjectError::NeedsConfirmation);
    }
    // Never nested in, nor committing, a transaction left open on this session.
    if let Ok(TransactionState::Open | TransactionState::Failed) =
        session.connection().transaction_state().await
    {
        return Err(ObjectError::TransactionOpen);
    }
    let statements = plan.statements();
    let [statement] = statements.as_slice() else {
        return Err(failed("the form wrote more than one statement".into()));
    };
    let events = session.run_generated(statement);
    let mut events = match history {
        Some((history, scope)) => history.observe_run(session, statement, scope, None, events),
        None => events,
    };
    let mut failure = None;
    while let Some(event) = events.next().await {
        match event {
            CoreEvent::StatementFailed { error, .. } => failure = Some(error.message),
            // Not expected from a CREATE; never kept.
            CoreEvent::ResultStarted { result, .. } => {
                session.results().remove(result);
            }
            CoreEvent::StatementStarted { .. }
            | CoreEvent::Rows { .. }
            | CoreEvent::ResultEnded { .. }
            | CoreEvent::Notice { .. }
            | CoreEvent::StatementFinished { .. }
            | CoreEvent::ScriptFinished { .. }
            | CoreEvent::ErrorPaused { .. }
            | CoreEvent::HistoryWarning { .. } => {}
        }
    }
    match failure {
        Some(message) => Err(failed(message)),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spelaion_dialect::{MysqlDialect, PostgresDialect};

    fn mysql_choices() -> NewSchemaChoices {
        NewSchemaChoices::Database {
            charsets: vec![
                CharacterSet {
                    name: "latin1".into(),
                    description: "cp1252 West European".into(),
                    default_collation: "latin1_swedish_ci".into(),
                },
                CharacterSet {
                    name: "utf8mb4".into(),
                    description: "UTF-8 Unicode".into(),
                    default_collation: "utf8mb4_0900_ai_ci".into(),
                },
            ],
            collations: vec![
                Collation {
                    name: "latin1_swedish_ci".into(),
                    charset: "latin1".into(),
                },
                Collation {
                    name: "utf8mb4_0900_ai_ci".into(),
                    charset: "utf8mb4".into(),
                },
                Collation {
                    name: "utf8mb4_bin".into(),
                    charset: "utf8mb4".into(),
                },
            ],
            default_charset: Some("utf8mb4".into()),
            default_collation: Some("utf8mb4_0900_ai_ci".into()),
        }
    }

    fn pg_choices() -> NewSchemaChoices {
        NewSchemaChoices::Schema {
            owners: vec!["app owner".into(), "postgres".into()],
            current_owner: Some("postgres".into()),
        }
    }

    fn request(name: &str) -> NewSchema {
        NewSchema {
            name: name.into(),
            ..NewSchema::default()
        }
    }

    fn script(
        dialect: &dyn Dialect,
        choices: &NewSchemaChoices,
        request: &NewSchema,
    ) -> Result<String, ObjectError> {
        new_schema_plan(dialect, choices, request).map(|plan| plan.script())
    }

    #[test]
    fn a_database_names_its_character_set_and_collation() {
        let dialect = MysqlDialect;
        let choices = mysql_choices();
        let mut asked = request("sales `2026`");
        asked.charset = Some("utf8mb4".into());
        asked.collation = Some("utf8mb4_bin".into());
        assert_eq!(
            script(&dialect, &choices, &asked).unwrap(),
            "CREATE DATABASE `sales ``2026``` CHARACTER SET utf8mb4 COLLATE utf8mb4_bin;\n"
        );
        // Without them the server's defaults apply.
        assert_eq!(
            script(&dialect, &choices, &request("plain")).unwrap(),
            "CREATE DATABASE `plain`;\n"
        );
        // A collation alone writes its character set too.
        let mut asked = request("x");
        asked.collation = Some("latin1_swedish_ci".into());
        assert_eq!(
            script(&dialect, &choices, &asked).unwrap(),
            "CREATE DATABASE `x` CHARACTER SET latin1 COLLATE latin1_swedish_ci;\n"
        );
    }

    #[test]
    fn a_database_takes_only_what_the_server_listed() {
        let dialect = MysqlDialect;
        let choices = mysql_choices();
        let mut asked = request("x");
        asked.charset = Some("utf8mb4; DROP DATABASE mysql".into());
        assert!(matches!(
            script(&dialect, &choices, &asked),
            Err(ObjectError::Unsupported(_))
        ));
        let mut asked = request("x");
        asked.charset = Some("latin1".into());
        asked.collation = Some("utf8mb4_bin".into());
        let error = script(&dialect, &choices, &asked).unwrap_err();
        assert_eq!(
            error.to_string(),
            "utf8mb4_bin is not a collation of character set latin1"
        );
        let mut asked = request("x");
        asked.owner = Some("root".into());
        assert!(script(&dialect, &choices, &asked).is_err());
        assert_eq!(
            script(&dialect, &choices, &request("  ")),
            Err(ObjectError::NoName)
        );
        assert!(script(&dialect, &choices, &request("a\nb")).is_err());
    }

    #[test]
    fn a_listed_name_with_other_characters_is_never_written_unquoted() {
        let choices = NewSchemaChoices::Database {
            charsets: vec![CharacterSet {
                name: "odd set".into(),
                description: String::new(),
                default_collation: String::new(),
            }],
            collations: Vec::new(),
            default_charset: None,
            default_collation: None,
        };
        let mut asked = request("x");
        asked.charset = Some("odd set".into());
        assert!(script(&MysqlDialect, &choices, &asked).is_err());
    }

    #[test]
    fn a_schema_names_its_owner_among_the_roles() {
        let dialect = PostgresDialect;
        let choices = pg_choices();
        assert_eq!(
            script(&dialect, &choices, &request("Sales")).unwrap(),
            "CREATE SCHEMA \"Sales\";\n"
        );
        let mut asked = request("sales");
        asked.owner = Some("app owner".into());
        assert_eq!(
            script(&dialect, &choices, &asked).unwrap(),
            "CREATE SCHEMA sales AUTHORIZATION \"app owner\";\n"
        );
        let mut asked = request("sales");
        asked.owner = Some("nobody".into());
        assert!(script(&dialect, &choices, &asked).is_err());
        let mut asked = request("sales");
        asked.charset = Some("UTF8".into());
        assert!(script(&dialect, &choices, &asked).is_err());
    }

    #[test]
    fn only_mysql_and_postgres_have_the_form() {
        assert_eq!(new_schema_form(&MysqlDialect), NewSchemaForm::Database);
        assert_eq!(new_schema_form(&PostgresDialect), NewSchemaForm::Schema);
        assert_eq!(
            new_schema_form(&spelaion_dialect::DuckdbDialect),
            NewSchemaForm::Template
        );
    }
}
