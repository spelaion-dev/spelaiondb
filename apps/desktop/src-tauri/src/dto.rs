//! Types that cross to the UI. Exported to TypeScript with `tauri-specta`; no `u64`
//! (it does not fit in JS): counters and ids as `u32`, large counts as `f64`.

use serde::{Deserialize, Serialize};
use specta::Type;
use spelaion_core::CoreEvent;
use spelaion_driver_api::{
    ConstraintKind, ObjectInfo, ObjectKind, SchemaObject, SchemaObjectKind, ServerObject,
    ServerObjectKind, TableInfo,
};

/// Include and exclude patterns for one kind of name (ADR-025).
#[derive(Debug, Clone, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct NameFilterItem {
    pub include: Vec<String>,
    pub exclude: Vec<String>,
}

impl From<NameFilterItem> for spelaion_driver_api::NameFilter {
    fn from(f: NameFilterItem) -> Self {
        Self {
            include: f.include,
            exclude: f.exclude,
        }
    }
}

/// What the system keychain does with a password saved in it (`spelaion-config`'s
/// `KeychainState`).
#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum KeychainStateItem {
    /// There is none: passwords are asked when connecting.
    Missing,
    /// It is only in memory: what is saved is lost when it restarts.
    InMemory,
    /// It keeps what is saved, or cannot say.
    Kept,
}

impl From<spelaion_config::KeychainState> for KeychainStateItem {
    fn from(state: spelaion_config::KeychainState) -> Self {
        use spelaion_config::KeychainState;
        match state {
            KeychainState::Missing => Self::Missing,
            KeychainState::InMemory => Self::InMemory,
            KeychainState::Kept => Self::Kept,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum FilterKindItem {
    Schemas,
    Objects,
    Columns,
}

impl From<FilterKindItem> for spelaion_core::FilterKind {
    fn from(kind: FilterKindItem) -> Self {
        match kind {
            FilterKindItem::Schemas => Self::Schemas,
            FilterKindItem::Objects => Self::Objects,
            FilterKindItem::Columns => Self::Columns,
        }
    }
}

/// A table chosen in the explorer, by schema and name.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TableRefItem {
    pub schema: String,
    pub name: String,
}

/// A connection's identity as the page holds it and sends it back (ADR-075, SDB-495): its
/// folder (the repository's canonical root as the core wrote it, none for a personal
/// connection) and its id's text. The core checks both against what is open before using it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionKeyItem {
    pub folder: Option<String>,
    pub id: String,
}

impl ConnectionKeyItem {
    /// The identity of the connection the local store keeps something under: its `scope` (the
    /// folder's text, empty for none) and its id (empty for none). A personal connection has
    /// no folder; a repository one kept outside any folder has no identity it can be found by.
    pub fn stored(scope: &str, connection: &str) -> Option<Self> {
        if connection.is_empty() {
            return None;
        }
        match spelaion_config::ConnectionId::parse(connection).source {
            spelaion_config::Source::User => Some(Self {
                folder: None,
                id: connection.to_owned(),
            }),
            spelaion_config::Source::Workspace => (!scope.is_empty()).then(|| Self {
                folder: Some(scope.to_owned()),
                id: connection.to_owned(),
            }),
        }
    }
}

impl From<&spelaion_config::ConnectionKey> for ConnectionKeyItem {
    fn from(key: &spelaion_config::ConnectionKey) -> Self {
        Self {
            folder: key.folder().map(|folder| folder.display().to_string()),
            id: key.id().to_string(),
        }
    }
}

/// An object bookmarked in the explorer (ADR-026).
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BookmarkItem {
    /// The connection's identity (ADR-075).
    pub connection: ConnectionKeyItem,
    /// The other database of the connection it is in (ADR-074, SDB-505); `None` for its own.
    pub database: Option<String>,
    /// The schema the object is in, or the schema itself (with an empty `name`).
    pub schema: String,
    pub name: String,
    pub kind: BookmarkKindItem,
    /// A function's arguments…; empty if nothing tells it apart from others of its name.
    pub detail: String,
}

/// What a bookmark points at: `schema`, a relation's kind or another object's, as the drivers
/// name them. Any other word is refused when the command is called (SDB-376).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum BookmarkKindItem {
    Schema,
    Table,
    PartitionedTable,
    View,
    MaterializedView,
    ForeignTable,
    Collection,
    NodeLabel,
    RelationshipType,
    Function,
    Procedure,
    Aggregate,
    Sequence,
    Trigger,
    Enum,
    Domain,
    Type,
    Event,
    Synonym,
    Sink,
    Connection,
    Secret,
}

impl From<spelaion_core::BookmarkKind> for BookmarkKindItem {
    fn from(kind: spelaion_core::BookmarkKind) -> Self {
        use spelaion_core::BookmarkKind as K;
        match kind {
            K::Schema => Self::Schema,
            K::Table => Self::Table,
            K::PartitionedTable => Self::PartitionedTable,
            K::View => Self::View,
            K::MaterializedView => Self::MaterializedView,
            K::ForeignTable => Self::ForeignTable,
            K::Collection => Self::Collection,
            K::NodeLabel => Self::NodeLabel,
            K::RelationshipType => Self::RelationshipType,
            K::Function => Self::Function,
            K::Procedure => Self::Procedure,
            K::Aggregate => Self::Aggregate,
            K::Sequence => Self::Sequence,
            K::Trigger => Self::Trigger,
            K::Enum => Self::Enum,
            K::Domain => Self::Domain,
            K::Type => Self::Type,
            K::Event => Self::Event,
            K::Synonym => Self::Synonym,
            K::Sink => Self::Sink,
            K::Connection => Self::Connection,
            K::Secret => Self::Secret,
        }
    }
}

impl From<BookmarkKindItem> for spelaion_core::BookmarkKind {
    fn from(kind: BookmarkKindItem) -> Self {
        use BookmarkKindItem as K;
        match kind {
            K::Schema => Self::Schema,
            K::Table => Self::Table,
            K::PartitionedTable => Self::PartitionedTable,
            K::View => Self::View,
            K::MaterializedView => Self::MaterializedView,
            K::ForeignTable => Self::ForeignTable,
            K::Collection => Self::Collection,
            K::NodeLabel => Self::NodeLabel,
            K::RelationshipType => Self::RelationshipType,
            K::Function => Self::Function,
            K::Procedure => Self::Procedure,
            K::Aggregate => Self::Aggregate,
            K::Sequence => Self::Sequence,
            K::Trigger => Self::Trigger,
            K::Enum => Self::Enum,
            K::Domain => Self::Domain,
            K::Type => Self::Type,
            K::Event => Self::Event,
            K::Synonym => Self::Synonym,
            K::Sink => Self::Sink,
            K::Connection => Self::Connection,
            K::Secret => Self::Secret,
        }
    }
}

impl BookmarkItem {
    /// A stored bookmark, on the connection whose identity is `connection` (ADR-075).
    pub fn stored(b: spelaion_core::Bookmark, connection: ConnectionKeyItem) -> Self {
        let spelaion_core::Bookmark {
            connection: _,
            database,
            schema,
            name,
            kind,
            detail,
        } = b;
        Self {
            connection,
            database,
            schema,
            name,
            kind: kind.into(),
            detail,
        }
    }
}

/// What the store keeps: the connection's id, under its identity's scope.
impl From<BookmarkItem> for spelaion_core::Bookmark {
    fn from(b: BookmarkItem) -> Self {
        let BookmarkItem {
            connection,
            database,
            schema,
            name,
            kind,
            detail,
        } = b;
        Self {
            connection: connection.id,
            database: database.filter(|d| !d.is_empty()),
            schema,
            name,
            kind: kind.into(),
            detail,
        }
    }
}

/// An object of the explorer by its path: its schema (empty for a schema itself) and its
/// names under it (a table, or a table and one of its columns).
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ObjectPathItem {
    pub schema: String,
    pub names: Vec<String>,
}

/// An object the explorer can change (ADR-026). The UI sends what the tree shows; the core
/// writes the statements.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ObjectTargetItem {
    Schema {
        name: String,
    },
    /// `relation` is the `kind` of an `ObjectItem`: `table`, `view`…
    Relation {
        schema: String,
        name: String,
        relation: String,
    },
    Column {
        schema: String,
        table: String,
        name: String,
    },
    Index {
        schema: String,
        table: String,
        name: String,
        primary: bool,
    },
    Constraint {
        schema: String,
        table: String,
        name: String,
        constraint: ConstraintKindItem,
    },
    ForeignKey {
        schema: String,
        table: String,
        name: String,
    },
    SchemaObject {
        object: SchemaObjectItem,
    },
}

impl TryFrom<ObjectTargetItem> for spelaion_core::ObjectTarget {
    type Error = String;
    fn try_from(item: ObjectTargetItem) -> Result<Self, String> {
        Ok(match item {
            ObjectTargetItem::Schema { name } => Self::Schema { name },
            ObjectTargetItem::Index {
                schema,
                table,
                name,
                primary,
            } => Self::Index {
                schema,
                table,
                name,
                primary,
            },
            ObjectTargetItem::Constraint {
                schema,
                table,
                name,
                constraint,
            } => Self::Constraint {
                schema,
                table,
                name,
                kind: constraint.into(),
            },
            ObjectTargetItem::ForeignKey {
                schema,
                table,
                name,
            } => Self::ForeignKey {
                schema,
                table,
                name,
            },
            ObjectTargetItem::SchemaObject { object } => Self::SchemaObject(object.into()),
            ObjectTargetItem::Relation {
                schema,
                name,
                relation,
            } => Self::Relation {
                schema,
                name,
                kind: match relation.as_str() {
                    "table" => ObjectKind::Table,
                    "partitioned_table" => ObjectKind::PartitionedTable,
                    "view" => ObjectKind::View,
                    "materialized_view" => ObjectKind::MaterializedView,
                    // Not a relation's: the core writes no object actions for the kinds of
                    // engines whose language is not SQL (ADR-056).
                    "foreign_table" => ObjectKind::ForeignTable,
                    other => return Err(format!("unknown kind of relation: {other}")),
                },
            },
            ObjectTargetItem::Column {
                schema,
                table,
                name,
            } => Self::Column {
                schema,
                table,
                name,
            },
        })
    }
}

/// What to do with an object of the explorer.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ObjectChangeItem {
    Rename {
        target: ObjectTargetItem,
        new_name: String,
    },
    Drop {
        target: ObjectTargetItem,
        cascade: bool,
    },
}

impl TryFrom<ObjectChangeItem> for spelaion_core::ObjectChange {
    type Error = String;
    fn try_from(item: ObjectChangeItem) -> Result<Self, String> {
        Ok(match item {
            ObjectChangeItem::Rename { target, new_name } => Self::Rename {
                target: target.try_into()?,
                new_name,
            },
            ObjectChangeItem::Drop { target, cascade } => Self::Drop {
                target: target.try_into()?,
                cascade,
            },
        })
    }
}

/// What "Open object by name" found: a relation or another object of a schema.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum FoundObjectItem {
    Relation { object: ObjectItem },
    SchemaObject { object: SchemaObjectItem },
}

impl From<spelaion_core::FoundObject> for FoundObjectItem {
    fn from(found: spelaion_core::FoundObject) -> Self {
        match found {
            spelaion_core::FoundObject::Relation(o) => Self::Relation { object: o.into() },
            spelaion_core::FoundObject::Other(o) => Self::SchemaObject { object: o.into() },
        }
    }
}

/// What the explorer may offer on a session's engine (ADR-026).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ObjectActionsItem {
    pub rename_views: bool,
    pub drop_schemas: bool,
    pub drop_constraints: bool,
    pub rebuild_drops: bool,
    pub routine_source: bool,
    pub routine_calls: bool,
    pub create: Vec<CreateKindItem>,
    /// How "New schema" works: a form (SDB-698) or the template in the editor.
    pub new_schema: NewSchemaFormItem,
    pub new_index: Vec<NewIndexKindItem>,
    pub active_schema: bool,
    pub add_constraints: bool,
    pub add_triggers: bool,
    pub before_triggers: bool,
    pub trigger_function: bool,
    pub add_check_constraints: bool,
    /// Rows can be imported into a table: the session's connection loads rows (`insert_rows`),
    /// never on an engine read as standard SQL (ADR-079, point 5).
    pub import_rows: bool,
}

#[derive(Debug, Clone, Deserialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum NewTableElementItem {
    Column {
        name: String,
        data_type: String,
        nullable: bool,
        default: String,
    },
    Constraint {
        name: String,
        constraint_kind: String,
        columns: Vec<String>,
        expression: String,
    },
    ForeignKey {
        name: String,
        columns: Vec<String>,
        referenced_schema: String,
        referenced_table: String,
        referenced_columns: Vec<String>,
    },
    Index {
        name: String,
        columns: Vec<String>,
        unique: bool,
    },
    Trigger {
        name: String,
        timing: String,
        event: String,
        body: String,
    },
}

impl From<NewTableElementItem> for spelaion_core::NewTableElement {
    fn from(item: NewTableElementItem) -> Self {
        use spelaion_core::NewTableElement as Element;
        match item {
            NewTableElementItem::Column {
                name,
                data_type,
                nullable,
                default,
            } => Element::Column {
                name,
                data_type,
                nullable,
                default,
            },
            NewTableElementItem::Constraint {
                name,
                constraint_kind,
                columns,
                expression,
            } => Element::Constraint {
                name,
                kind: constraint_kind,
                columns,
                expression,
            },
            NewTableElementItem::ForeignKey {
                name,
                columns,
                referenced_schema,
                referenced_table,
                referenced_columns,
            } => Element::ForeignKey {
                name,
                columns,
                referenced_schema,
                referenced_table,
                referenced_columns,
            },
            NewTableElementItem::Index {
                name,
                columns,
                unique,
            } => Element::Index {
                name,
                columns,
                unique,
            },
            NewTableElementItem::Trigger {
                name,
                timing,
                event,
                body,
            } => Element::Trigger {
                name,
                timing,
                event,
                body,
            },
        }
    }
}

/// What can be added on the columns chosen in the explorer (see `spelaion_core::NewIndexKind`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum NewIndexKindItem {
    Index,
    UniqueIndex,
    UniqueConstraint,
    PrimaryKey,
}

impl From<spelaion_core::NewIndexKind> for NewIndexKindItem {
    fn from(kind: spelaion_core::NewIndexKind) -> Self {
        use spelaion_core::NewIndexKind;
        match kind {
            NewIndexKind::Index => Self::Index,
            NewIndexKind::UniqueIndex => Self::UniqueIndex,
            NewIndexKind::UniqueConstraint => Self::UniqueConstraint,
            NewIndexKind::PrimaryKey => Self::PrimaryKey,
        }
    }
}

impl From<NewIndexKindItem> for spelaion_core::NewIndexKind {
    fn from(kind: NewIndexKindItem) -> Self {
        match kind {
            NewIndexKindItem::Index => Self::Index,
            NewIndexKindItem::UniqueIndex => Self::UniqueIndex,
            NewIndexKindItem::UniqueConstraint => Self::UniqueConstraint,
            NewIndexKindItem::PrimaryKey => Self::PrimaryKey,
        }
    }
}

/// What "Create" in the explorer can start (see `spelaion_core::CreateKind`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum CreateKindItem {
    Table,
    View,
    MaterializedView,
    Sequence,
    Schema,
}

impl From<spelaion_core::CreateKind> for CreateKindItem {
    fn from(kind: spelaion_core::CreateKind) -> Self {
        use spelaion_core::CreateKind;
        match kind {
            CreateKind::Table => Self::Table,
            CreateKind::View => Self::View,
            CreateKind::MaterializedView => Self::MaterializedView,
            CreateKind::Sequence => Self::Sequence,
            CreateKind::Schema => Self::Schema,
        }
    }
}

impl From<CreateKindItem> for spelaion_core::CreateKind {
    fn from(kind: CreateKindItem) -> Self {
        match kind {
            CreateKindItem::Table => Self::Table,
            CreateKindItem::View => Self::View,
            CreateKindItem::MaterializedView => Self::MaterializedView,
            CreateKindItem::Sequence => Self::Sequence,
            CreateKindItem::Schema => Self::Schema,
        }
    }
}

/// How "New schema" works on an engine (see `spelaion_core::NewSchemaForm`).
#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum NewSchemaFormItem {
    /// MySQL and MariaDB: a database with its character set and collation.
    Database,
    /// PostgreSQL: a schema with its owner.
    Schema,
    /// The statement opens in the editor (ADR-026).
    Template,
}

impl From<spelaion_core::NewSchemaForm> for NewSchemaFormItem {
    fn from(form: spelaion_core::NewSchemaForm) -> Self {
        use spelaion_core::NewSchemaForm;
        match form {
            NewSchemaForm::Database => Self::Database,
            NewSchemaForm::Schema => Self::Schema,
            NewSchemaForm::Template => Self::Template,
        }
    }
}

/// A character set the server lists, for the new database form.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CharacterSetItem {
    pub name: String,
    pub description: String,
    pub default_collation: String,
}

/// A collation the server lists, and its character set.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CollationItem {
    pub name: String,
    pub charset: String,
}

/// What the new schema form offers, as the server lists it (SDB-698).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum NewSchemaChoicesItem {
    Database {
        charsets: Vec<CharacterSetItem>,
        collations: Vec<CollationItem>,
        default_charset: Option<String>,
        default_collation: Option<String>,
    },
    Schema {
        owners: Vec<String>,
        current_owner: Option<String>,
    },
}

impl From<spelaion_core::NewSchemaChoices> for NewSchemaChoicesItem {
    fn from(choices: spelaion_core::NewSchemaChoices) -> Self {
        use spelaion_core::NewSchemaChoices;
        match choices {
            NewSchemaChoices::Database {
                charsets,
                collations,
                default_charset,
                default_collation,
            } => Self::Database {
                charsets: charsets
                    .into_iter()
                    .map(|c| CharacterSetItem {
                        name: c.name,
                        description: c.description,
                        default_collation: c.default_collation,
                    })
                    .collect(),
                collations: collations
                    .into_iter()
                    .map(|c| CollationItem {
                        name: c.name,
                        charset: c.charset,
                    })
                    .collect(),
                default_charset,
                default_collation,
            },
            NewSchemaChoices::Schema {
                owners,
                current_owner,
            } => Self::Schema {
                owners,
                current_owner,
            },
        }
    }
}

/// What the new schema form asks for; the core checks it against the server's lists.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct NewSchemaItem {
    pub name: String,
    pub charset: Option<String>,
    pub collation: Option<String>,
    pub owner: Option<String>,
}

impl From<NewSchemaItem> for spelaion_core::NewSchema {
    fn from(item: NewSchemaItem) -> Self {
        Self {
            name: item.name,
            charset: item.charset,
            collation: item.collation,
            owner: item.owner,
        }
    }
}

impl From<spelaion_core::ObjectActions> for ObjectActionsItem {
    fn from(actions: spelaion_core::ObjectActions) -> Self {
        let spelaion_core::ObjectActions {
            rename_views,
            drop_schemas,
            drop_constraints,
            rebuild_drops,
            routine_source,
            routine_calls,
            create,
            new_schema,
            new_index,
            active_schema,
            add_constraints,
            add_triggers,
            before_triggers,
            trigger_function,
            add_check_constraints,
        } = actions;
        Self {
            rename_views,
            drop_schemas,
            drop_constraints,
            rebuild_drops,
            routine_source,
            routine_calls,
            create: create.into_iter().map(CreateKindItem::from).collect(),
            new_schema: new_schema.into(),
            new_index: new_index.into_iter().map(NewIndexKindItem::from).collect(),
            active_schema,
            add_constraints,
            add_triggers,
            before_triggers,
            trigger_function,
            add_check_constraints,
            // The connection's, not the dialect's: `object_actions` sets it.
            import_rows: false,
        }
    }
}

/// A column as a structure form shows it (ADR-047): every field is SQL as the engine writes it.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct EditableColumnItem {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub default: Option<String>,
    pub comment: Option<String>,
    pub generated: bool,
}

/// A table's columns for its structure form, and what the engine does with a change.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TableStructureItem {
    pub columns: Vec<EditableColumnItem>,
    /// The table's comment (SDB-393).
    pub comment: Option<String>,
    pub comments: bool,
    pub transactional: bool,
    pub rebuilds: bool,
}

impl From<spelaion_core::TableStructure> for TableStructureItem {
    fn from(structure: spelaion_core::TableStructure) -> Self {
        Self {
            columns: structure
                .columns
                .into_iter()
                .map(|c| EditableColumnItem {
                    name: c.name,
                    data_type: c.data_type,
                    nullable: c.nullable,
                    default: c.default,
                    comment: c.comment,
                    generated: c.generated,
                })
                .collect(),
            comment: structure.comment,
            comments: structure.comments,
            transactional: structure.transactional,
            rebuilds: structure.rebuilds,
        }
    }
}

/// A column's new state in a structure form.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ColumnEditItem {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub default: Option<String>,
    pub comment: Option<String>,
}

/// A constraint a structure form drops, by its name in the catalog.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum DroppedConstraintItem {
    Constraint { name: String },
    ForeignKey { name: String },
}

/// What a structure form asks for on one table; the core writes the SQL.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TableAlterationItem {
    pub schema: String,
    pub table: String,
    pub columns: Vec<ColumnEditItem>,
    pub drop: Vec<DroppedConstraintItem>,
    /// The table's comment as the form holds it (null or empty: none); the core changes it only
    /// when it differs from the catalog's (SDB-393).
    pub comment: Option<String>,
}

impl From<TableAlterationItem> for spelaion_core::TableAlteration {
    fn from(item: TableAlterationItem) -> Self {
        Self {
            schema: item.schema,
            table: item.table,
            columns: item
                .columns
                .into_iter()
                .map(|c| spelaion_core::ColumnEdit {
                    name: c.name,
                    data_type: c.data_type,
                    nullable: c.nullable,
                    default: c.default,
                    comment: c.comment,
                })
                .collect(),
            drop: item
                .drop
                .into_iter()
                .map(|d| match d {
                    DroppedConstraintItem::Constraint { name } => {
                        spelaion_core::DroppedConstraint::Constraint { name }
                    }
                    DroppedConstraintItem::ForeignKey { name } => {
                        spelaion_core::DroppedConstraint::ForeignKey { name }
                    }
                })
                .collect(),
            comment: Some(item.comment),
        }
    }
}

/// A statement of a structure script that needs confirmation: its position in `statements`.
#[derive(Debug, Clone, Copy, Serialize, Type)]
pub struct PlanRiskItem {
    pub statement: u32,
    pub risk: RiskKind,
}

/// The script a structure form would run, written by the core, to show before it does.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AlterationPreviewItem {
    /// The whole script, as shown and as sent back to apply it.
    pub sql: String,
    /// Each statement, in the order it runs.
    pub statements: Vec<String>,
    pub risks: Vec<PlanRiskItem>,
    pub transactional: bool,
    pub rebuilds: bool,
}

/// A column of the create table form (ADR-047).
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct NewColumnItem {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub default: Option<String>,
    pub comment: Option<String>,
}

/// A foreign key of the create table form; an empty name is written by the core.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct NewForeignKeyItem {
    pub name: String,
    pub columns: Vec<String>,
    pub referenced_schema: String,
    pub referenced_table: String,
    pub referenced_columns: Vec<String>,
}

/// An index of the create table form; an empty name is written by the core.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct NewIndexItem {
    pub name: String,
    pub columns: Vec<String>,
    pub unique: bool,
}

/// What the create table form asks for; the core writes the SQL.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct NewTableItem {
    pub schema: String,
    pub name: String,
    pub columns: Vec<NewColumnItem>,
    pub primary_key: Vec<String>,
    pub foreign_keys: Vec<NewForeignKeyItem>,
    pub indexes: Vec<NewIndexItem>,
}

impl From<NewTableItem> for spelaion_core::NewTable {
    fn from(item: NewTableItem) -> Self {
        Self {
            schema: item.schema,
            name: item.name,
            columns: item
                .columns
                .into_iter()
                .map(|c| spelaion_core::NewColumn {
                    name: c.name,
                    data_type: c.data_type,
                    nullable: c.nullable,
                    default: c.default,
                    comment: c.comment,
                })
                .collect(),
            primary_key: item.primary_key,
            foreign_keys: item
                .foreign_keys
                .into_iter()
                .map(|k| spelaion_core::NewForeignKey {
                    name: k.name,
                    columns: k.columns,
                    referenced_schema: k.referenced_schema,
                    referenced_table: k.referenced_table,
                    referenced_columns: k.referenced_columns,
                })
                .collect(),
            indexes: item
                .indexes
                .into_iter()
                .map(|i| spelaion_core::NewIndex {
                    name: i.name,
                    columns: i.columns,
                    unique: i.unique,
                })
                .collect(),
        }
    }
}

impl AlterationPreviewItem {
    /// A plan as the dialogs show it, with the risks the connection's safeguards see.
    pub fn new(
        plan: &spelaion_core::AlterationPlan,
        dialect: &dyn spelaion_driver_api::Dialect,
        safeguards: &spelaion_config::Safeguards,
    ) -> Self {
        Self {
            sql: plan.script(),
            statements: plan.statements().into_iter().map(String::from).collect(),
            risks: plan
                .risks(dialect, safeguards)
                .into_iter()
                .map(|risk| PlanRiskItem {
                    statement: u32::try_from(risk.statement.saturating_sub(1)).unwrap_or(u32::MAX),
                    risk: risk.risk.into(),
                })
                .collect(),
            transactional: plan.transactional(),
            rebuilds: plan.rebuilds(),
        }
    }
}

/// What "Edit source" opens (ADR-047): a view, or a function or procedure.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SourceTargetItem {
    View { schema: String, name: String },
    Routine { object: SchemaObjectItem },
}

impl From<SourceTargetItem> for spelaion_core::SourceTarget {
    fn from(item: SourceTargetItem) -> Self {
        match item {
            SourceTargetItem::View { schema, name } => Self::View { schema, name },
            SourceTargetItem::Routine { object } => Self::Routine(object.into()),
        }
    }
}

/// The SQL of a change to show, and whether its object can be dropped in cascade.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ObjectChangePreview {
    pub sql: String,
    pub cascade: bool,
}

/// What "Hide" and "Show only" in the explorer do with one name.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum FilterActionItem {
    Hide,
    ShowOnly,
}

/// A connection's explorer filter: personal, per workspace and connection (ADR-025).
#[derive(Debug, Clone, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ExplorerFilterItem {
    pub schemas: NameFilterItem,
    pub objects: NameFilterItem,
    pub columns: NameFilterItem,
}

impl From<spelaion_core::ExplorerFilter> for ExplorerFilterItem {
    fn from(f: spelaion_core::ExplorerFilter) -> Self {
        Self {
            schemas: NameFilterItem {
                include: f.schema_include,
                exclude: f.schema_exclude,
            },
            objects: NameFilterItem {
                include: f.object_include,
                exclude: f.object_exclude,
            },
            columns: NameFilterItem {
                include: f.column_include,
                exclude: f.column_exclude,
            },
        }
    }
}

impl From<ExplorerFilterItem> for spelaion_core::ExplorerFilter {
    fn from(f: ExplorerFilterItem) -> Self {
        Self {
            schema_include: f.schemas.include,
            schema_exclude: f.schemas.exclude,
            object_include: f.objects.include,
            object_exclude: f.objects.exclude,
            column_include: f.columns.include,
            column_exclude: f.columns.exclude,
        }
    }
}

/// How the explorer shows its tree; personal, like the theme.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ExplorerPreferencesItem {
    pub show_system: bool,
    pub sort_alphabetically: bool,
    pub sort_ignore_case: bool,
    pub folders_first: bool,
    pub connected_only: bool,
    pub server_side_filters: bool,
    pub link_with_editor: bool,
    pub recent_connections: u32,
}

impl From<spelaion_core::ExplorerPreferences> for ExplorerPreferencesItem {
    fn from(p: spelaion_core::ExplorerPreferences) -> Self {
        let spelaion_core::ExplorerPreferences {
            show_system,
            sort_alphabetically,
            sort_ignore_case,
            folders_first,
            connected_only,
            server_side_filters,
            link_with_editor,
            recent_connections,
        } = p;
        Self {
            show_system,
            sort_alphabetically,
            sort_ignore_case,
            folders_first,
            connected_only,
            server_side_filters,
            link_with_editor,
            recent_connections,
        }
    }
}

impl From<ExplorerPreferencesItem> for spelaion_core::ExplorerPreferences {
    fn from(p: ExplorerPreferencesItem) -> Self {
        let ExplorerPreferencesItem {
            show_system,
            sort_alphabetically,
            sort_ignore_case,
            folders_first,
            connected_only,
            server_side_filters,
            link_with_editor,
            recent_connections,
        } = p;
        Self {
            show_system,
            sort_alphabetically,
            sort_ignore_case,
            folders_first,
            connected_only,
            server_side_filters,
            link_with_editor,
            recent_connections,
        }
    }
}

/// One of the user's own editor snippets (SDB-384): text the editor inserts when its name is
/// typed before Tab. The core checks it before it is saved.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct EditorSnippetItem {
    /// What is typed before Tab.
    pub name: String,
    pub description: String,
    /// The text inserted, with its fields (`${1:name}`).
    pub body: String,
}

impl From<spelaion_core::EditorSnippet> for EditorSnippetItem {
    fn from(snippet: spelaion_core::EditorSnippet) -> Self {
        Self {
            name: snippet.name,
            description: snippet.description,
            body: snippet.body,
        }
    }
}

impl From<EditorSnippetItem> for spelaion_core::EditorSnippet {
    fn from(snippet: EditorSnippetItem) -> Self {
        Self {
            name: snippet.name,
            description: snippet.description,
            body: snippet.body,
        }
    }
}

/// What a settings file holds, and what importing it changes or changed (SDB-31).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SettingsSummaryItem {
    pub app_version: String,
    pub exported_at: String,
    /// Settings other than shortcuts and snippets.
    pub settings: u32,
    pub shortcuts: u32,
    pub snippets: u32,
    /// `${user.…}` variables that are new or get another value.
    pub variables: Vec<String>,
    /// The tunnels' local port range it sets, as `[min, max]`.
    pub tunnel_ports: Option<TunnelPortsItem>,
    pub masking_added: Vec<String>,
    pub types_added: Vec<String>,
    pub types_kept: Vec<String>,
    /// The MCP read-only mode is on here and stays on, though the file has it off.
    pub mcp_read_only_kept: bool,
    /// What the file has that this version does not know, left out.
    pub skipped: Vec<String>,
}

impl From<spelaion_core::SettingsSummary> for SettingsSummaryItem {
    fn from(summary: spelaion_core::SettingsSummary) -> Self {
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        Self {
            app_version: summary.app_version,
            exported_at: summary.exported_at,
            settings: count(summary.settings),
            shortcuts: count(summary.shortcuts),
            snippets: count(summary.snippets),
            variables: summary.variables,
            tunnel_ports: summary
                .tunnel_ports
                .map(|(min, max)| TunnelPortsItem { min, max }),
            masking_added: summary.masking_added,
            types_added: summary.types_added,
            types_kept: summary.types_kept,
            mcp_read_only_kept: summary.mcp_read_only_kept,
            skipped: summary.skipped,
        }
    }
}

/// How much a log entry matters (SDB-31); as a filter, the least important level shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum LogLevelItem {
    Error,
    Warning,
    Info,
}

impl From<LogLevelItem> for spelaion_core::LogLevel {
    fn from(level: LogLevelItem) -> Self {
        match level {
            LogLevelItem::Error => spelaion_core::LogLevel::Error,
            LogLevelItem::Warning => spelaion_core::LogLevel::Warning,
            LogLevelItem::Info => spelaion_core::LogLevel::Info,
        }
    }
}

impl From<spelaion_core::LogLevel> for LogLevelItem {
    fn from(level: spelaion_core::LogLevel) -> Self {
        match level {
            spelaion_core::LogLevel::Error => LogLevelItem::Error,
            spelaion_core::LogLevel::Warning => LogLevelItem::Warning,
            spelaion_core::LogLevel::Info => LogLevelItem::Info,
        }
    }
}

/// One entry of the app log, scrubbed by the core.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LogEntryItem {
    /// When it was written (UTC, ISO 8601); empty for a line the log did not write.
    pub time: String,
    pub level: LogLevelItem,
    pub message: String,
}

/// What Settings › Logs shows: the entries a filter keeps, newest first, how many of each
/// level the log has, and where its file is.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LogPageItem {
    pub path: String,
    pub entries: Vec<LogEntryItem>,
    pub errors: u32,
    pub warnings: u32,
    pub infos: u32,
}

impl LogPageItem {
    pub fn new(path: &std::path::Path, page: spelaion_core::LogPage) -> Self {
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        Self {
            path: path.display().to_string(),
            entries: page
                .entries
                .into_iter()
                .map(|entry| LogEntryItem {
                    time: entry.time,
                    level: entry.level.into(),
                    message: entry.message,
                })
                .collect(),
            errors: count(page.errors),
            warnings: count(page.warnings),
            infos: count(page.infos),
        }
    }
}

/// What exporting personal connections wrote (ADR-088).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionsExportedItem {
    pub connections: u32,
    pub network_profiles: u32,
    /// Keychain passwords carried, encrypted.
    pub secrets: u32,
    /// No system keychain here: no password could be carried.
    pub without_keychain: bool,
    /// Network profiles the connections name that are not personal: not in the file.
    pub profiles_not_carried: Vec<String>,
}

impl From<spelaion_config::ConnectionsExported> for ConnectionsExportedItem {
    fn from(exported: spelaion_config::ConnectionsExported) -> Self {
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        Self {
            connections: count(exported.connections),
            network_profiles: count(exported.network_profiles),
            secrets: count(exported.secrets),
            without_keychain: exported.without_keychain,
            profiles_not_carried: exported.profiles_not_carried,
        }
    }
}

/// Whether an item of a connections file is a connection or a network profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum TransferItemKindItem {
    Connection,
    NetworkProfile,
}

impl From<spelaion_config::ItemKind> for TransferItemKindItem {
    fn from(kind: spelaion_config::ItemKind) -> Self {
        match kind {
            spelaion_config::ItemKind::Connection => TransferItemKindItem::Connection,
            spelaion_config::ItemKind::NetworkProfile => TransferItemKindItem::NetworkProfile,
        }
    }
}

/// What importing an item of a connections file would do, as the core decided.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ImportStateItem {
    New,
    Exists,
    Refused { reason: String },
    Invalid { reason: String },
}

/// One item of a connections file, as its import preview shows it.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionImportItem {
    pub kind: TransferItemKindItem,
    pub id: String,
    pub name: String,
    pub state: ImportStateItem,
    pub secrets: u32,
}

impl From<spelaion_config::ImportItem> for ConnectionImportItem {
    fn from(item: spelaion_config::ImportItem) -> Self {
        Self {
            kind: item.kind.into(),
            id: item.id,
            name: item.name,
            state: match item.state {
                spelaion_config::ItemState::New => ImportStateItem::New,
                spelaion_config::ItemState::Exists => ImportStateItem::Exists,
                spelaion_config::ItemState::Refused(reason) => ImportStateItem::Refused { reason },
                spelaion_config::ItemState::Invalid(reason) => ImportStateItem::Invalid { reason },
            },
            secrets: u32::try_from(item.secrets).unwrap_or(u32::MAX),
        }
    }
}

/// What happened to an item on import.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ImportOutcomeItem {
    Added,
    Replaced,
    Skipped,
    NotImported { reason: String },
    Failed { reason: String },
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionImportResultItem {
    pub kind: TransferItemKindItem,
    pub id: String,
    pub outcome: ImportOutcomeItem,
}

impl From<spelaion_config::ImportResult> for ConnectionImportResultItem {
    fn from(result: spelaion_config::ImportResult) -> Self {
        Self {
            kind: result.kind.into(),
            id: result.id,
            outcome: match result.outcome {
                spelaion_config::ItemOutcome::Added => ImportOutcomeItem::Added,
                spelaion_config::ItemOutcome::Replaced => ImportOutcomeItem::Replaced,
                spelaion_config::ItemOutcome::Skipped => ImportOutcomeItem::Skipped,
                spelaion_config::ItemOutcome::NotImported(reason) => {
                    ImportOutcomeItem::NotImported { reason }
                }
                spelaion_config::ItemOutcome::Failed(reason) => {
                    ImportOutcomeItem::Failed { reason }
                }
            },
        }
    }
}

/// One command whose keyboard shortcut the user changed (SDB-447, ADR-064): its id in the
/// app's registry and the keys it now has, as the registry writes them, or none.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutOverrideItem {
    pub command: String,
    pub keys: Option<String>,
}

impl From<spelaion_core::ShortcutOverride> for ShortcutOverrideItem {
    fn from(change: spelaion_core::ShortcutOverride) -> Self {
        Self {
            command: change.command,
            keys: change.keys,
        }
    }
}

impl From<ShortcutOverrideItem> for spelaion_core::ShortcutOverride {
    fn from(change: ShortcutOverrideItem) -> Self {
        Self {
            command: change.command,
            keys: change.keys,
        }
    }
}

/// The limits the core holds an editor snippet and the template of new scripts to, for the
/// settings page to show (the core is what enforces them).
#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct EditorSnippetLimits {
    pub name: u32,
    pub description: u32,
    pub body: u32,
    pub snippets: u32,
    pub template: u32,
}

/// Personal editor preferences; all fields checked by the core store.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct EditorPreferencesItem {
    pub font: String,
    pub font_size: u8,
    pub line_height: u8,
    /// The editor's zoom in percent (SDB-389): it multiplies the font size and line height.
    pub zoom: u16,
    pub tab_size: u8,
    pub line_numbers: bool,
    pub word_wrap: bool,
    pub keyword_case: String,
    pub indent: u8,
    pub comma_position: String,
}
impl From<spelaion_core::EditorPreferences> for EditorPreferencesItem {
    fn from(p: spelaion_core::EditorPreferences) -> Self {
        let spelaion_core::EditorPreferences {
            font,
            font_size,
            line_height,
            zoom,
            tab_size,
            line_numbers,
            word_wrap,
            keyword_case,
            indent,
            comma_position,
        } = p;
        Self {
            font,
            font_size,
            line_height,
            zoom,
            tab_size,
            line_numbers,
            word_wrap,
            keyword_case,
            indent,
            comma_position,
        }
    }
}
impl From<EditorPreferencesItem> for spelaion_core::EditorPreferences {
    fn from(p: EditorPreferencesItem) -> Self {
        let EditorPreferencesItem {
            font,
            font_size,
            line_height,
            zoom,
            tab_size,
            line_numbers,
            word_wrap,
            keyword_case,
            indent,
            comma_position,
        } = p;
        Self {
            font,
            font_size,
            line_height,
            zoom,
            tab_size,
            line_numbers,
            word_wrap,
            keyword_case,
            indent,
            comma_position,
        }
    }
}

/// The steps the interface size and the editor's zoom move through (SDB-389), in percent:
/// the core's lists, so the page never offers one the core would refuse.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SizeStepsItem {
    pub interface_sizes: Vec<u16>,
    pub default_interface_size: u16,
    pub editor_zooms: Vec<u16>,
    pub default_editor_zoom: u16,
}

/// The side panel as the user left it (SDB-451), with the widths the core allows it.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SidePanelItem {
    pub hidden: bool,
    pub width: u32,
    pub min_width: u32,
    pub max_width: u32,
    pub default_width: u32,
}

impl From<spelaion_core::SidePanelPreferences> for SidePanelItem {
    fn from(preferences: spelaion_core::SidePanelPreferences) -> Self {
        Self {
            hidden: preferences.hidden,
            width: preferences.width,
            min_width: spelaion_core::SIDE_PANEL_MIN_WIDTH,
            max_width: spelaion_core::SIDE_PANEL_MAX_WIDTH,
            default_width: spelaion_core::SIDE_PANEL_DEFAULT_WIDTH,
        }
    }
}

/// The map view's background (ADR-045): tiles from the user's server, off by default.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MapPreferencesItem {
    pub tiles: bool,
    pub tile_name: String,
    /// An image address with `{z}`, `{x}` and `{y}`.
    pub tile_url: String,
    pub tile_attribution: String,
    /// Where the attribution links to; empty for no link (ADR-085).
    pub tile_attribution_url: String,
}

impl From<spelaion_core::MapPreferences> for MapPreferencesItem {
    fn from(p: spelaion_core::MapPreferences) -> Self {
        let spelaion_core::MapPreferences {
            tiles,
            tile_name,
            tile_url,
            tile_attribution,
            tile_attribution_url,
        } = p;
        Self {
            tiles,
            tile_name,
            tile_url,
            tile_attribution,
            tile_attribution_url,
        }
    }
}

impl From<MapPreferencesItem> for spelaion_core::MapPreferences {
    fn from(p: MapPreferencesItem) -> Self {
        let MapPreferencesItem {
            tiles,
            tile_name,
            tile_url,
            tile_attribution,
            tile_attribution_url,
        } = p;
        Self {
            tiles,
            tile_name,
            tile_url,
            tile_attribution,
            tile_attribution_url,
        }
    }
}

/// A cell or a column read as geometry, for the map (ADR-045): GeoJSON from the core, never
/// the database's bytes.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct GeoItem {
    pub geometry: spelaion_core::Geometry,
    pub srid: Option<u32>,
    pub format: spelaion_core::GeoFormat,
    pub dimensions: spelaion_core::Dimensions,
    pub crs: spelaion_core::MapCrs,
    pub bounds: Option<spelaion_core::Bounds>,
}

impl From<spelaion_core::GeoValue> for GeoItem {
    fn from(value: spelaion_core::GeoValue) -> Self {
        Self {
            crs: value.crs(),
            bounds: value.geometry.bounds(),
            geometry: value.geometry,
            srid: value.srid,
            format: value.format,
            dimensions: value.dimensions,
        }
    }
}

/// One shape of a column's map and the row of the current view it is on.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MapShapeItem {
    pub row: u32,
    pub geometry: spelaion_core::Geometry,
}

/// A column of a result on one map, and what was left out of it.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ColumnMapItem {
    pub shapes: Vec<MapShapeItem>,
    pub srid: Option<u32>,
    pub mixed_srids: bool,
    pub crs: spelaion_core::MapCrs,
    pub bounds: Option<spelaion_core::Bounds>,
    pub rows_read: u32,
    pub nulls: u32,
    pub unreadable: u32,
    /// SQL Server values of a type the plugin did not name, with an SRID: not drawn (SDB-213).
    pub type_unknown: u32,
    pub too_big: u32,
    pub truncated: bool,
    /// The most shapes a column's map holds.
    pub max_shapes: u32,
}

impl From<spelaion_core::ColumnMap> for ColumnMapItem {
    fn from(map: spelaion_core::ColumnMap) -> Self {
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        Self {
            shapes: map
                .shapes
                .into_iter()
                .map(|s| MapShapeItem {
                    row: count(s.row),
                    geometry: s.geometry,
                })
                .collect(),
            srid: map.srid,
            mixed_srids: map.mixed_srids,
            crs: map.crs,
            bounds: map.bounds,
            rows_read: count(map.rows_read),
            nulls: count(map.nulls),
            unreadable: count(map.unreadable),
            type_unknown: count(map.type_unknown),
            too_big: count(map.too_big),
            truncated: map.truncated,
            max_shapes: count(spelaion_core::MAP_MAX_SHAPES),
        }
    }
}

/// How the result grid draws its cells and how many result tabs an editor tab keeps;
/// personal, like the theme.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct GridPreferencesItem {
    pub viewer_wrap: bool,
    pub zebra: bool,
    pub null_text: bool,
    pub bool_checkboxes: bool,
    pub result_tabs: u32,
    /// Values colored by their type.
    pub colorize: bool,
    /// The column header shows the column's type, and its comment where it is known.
    pub header_type: bool,
    pub header_comment: bool,
    /// The grid's own font size, in pixels.
    pub font_size: u32,
}

/// How the grid shows values (SDB-385): `strftime` patterns (empty: as the database prints
/// it), a number's marks, the display time zone and how binary reads. The core checks it.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DisplayFormatItem {
    /// Everything as the database prints it, whatever the rest says.
    pub as_stored: bool,
    pub date: String,
    pub time: String,
    pub timestamp: String,
    /// `none`, `comma`, `dot`, `space` or `apostrophe`.
    pub grouping: String,
    /// `dot` or `comma`.
    pub decimal: String,
    /// An IANA name, `local` for this computer's, or empty.
    pub time_zone: String,
    /// `hex`, `utf8`, `latin1` or `base64`.
    pub binary: String,
}

impl From<&spelaion_core::DisplayFormat> for DisplayFormatItem {
    fn from(format: &spelaion_core::DisplayFormat) -> Self {
        Self {
            as_stored: format.as_stored,
            date: format.date.clone(),
            time: format.time.clone(),
            timestamp: format.timestamp.clone(),
            grouping: format.grouping.as_str().into(),
            decimal: format.decimal.as_str().into(),
            time_zone: format.time_zone.clone(),
            binary: format.binary.as_str().into(),
        }
    }
}

impl DisplayFormatItem {
    /// The settings as the core reads them; a mark or a binary form it does not know is
    /// refused, not guessed.
    pub fn into_format(self) -> Result<spelaion_core::DisplayFormat, String> {
        Ok(spelaion_core::DisplayFormat {
            as_stored: self.as_stored,
            date: self.date,
            time: self.time,
            timestamp: self.timestamp,
            grouping: spelaion_core::Grouping::parse(&self.grouping)
                .ok_or("unknown digit grouping")?,
            decimal: spelaion_core::DecimalMark::parse(&self.decimal)
                .ok_or("unknown decimal mark")?,
            time_zone: self.time_zone,
            binary: spelaion_core::BinaryDisplay::parse(&self.binary)
                .ok_or("unknown binary display")?,
        })
    }
}

impl From<spelaion_core::GridPreferences> for GridPreferencesItem {
    fn from(p: spelaion_core::GridPreferences) -> Self {
        let spelaion_core::GridPreferences {
            viewer_wrap,
            zebra,
            null_text,
            bool_checkboxes,
            result_tabs,
            colorize,
            header_type,
            header_comment,
            font_size,
        } = p;
        Self {
            viewer_wrap,
            zebra,
            null_text,
            bool_checkboxes,
            result_tabs,
            colorize,
            header_type,
            header_comment,
            font_size,
        }
    }
}

impl From<GridPreferencesItem> for spelaion_core::GridPreferences {
    fn from(p: GridPreferencesItem) -> Self {
        let GridPreferencesItem {
            viewer_wrap,
            zebra,
            null_text,
            bool_checkboxes,
            result_tabs,
            colorize,
            header_type,
            header_comment,
            font_size,
        } = p;
        Self {
            viewer_wrap,
            zebra,
            null_text,
            bool_checkboxes,
            result_tabs,
            colorize,
            header_type,
            header_comment,
            font_size,
        }
    }
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceInfo {
    pub workspace: Option<String>,
    pub trusted: bool,
    pub has_workspace_connections: bool,
    pub user_dir: String,
    /// Configuration files with errors, with file:line:column.
    pub problems: Vec<String>,
}

/// The folders the window holds open (ADR-075, SDB-500), in the order they were opened. The
/// page shows the last one (`WorkspaceInfo`) until it shows several.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenFoldersItem {
    pub folders: Vec<OpenFolderItem>,
    /// The personal layer's configuration files with errors, with file:line:column: every
    /// folder loads the same personal layer, so they are listed once, not in each folder's
    /// `problems` (SDB-530).
    pub personal_problems: Vec<String>,
    /// Every folder of connections there is, empty ones included: the explorer draws those no
    /// connection's identifier names.
    pub connection_folders: Vec<crate::connection_moves::ConnectionFolderItem>,
}

/// A folder `add_folder` opened, or found open already (ADR-075).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AddedFolderItem {
    /// Its canonical root, as `OpenFolderItem::root` names it.
    pub root: String,
    pub folders: Vec<OpenFolderItem>,
}

/// Why a folder did not open: a disk that does not answer is worded by the page, in the app's
/// language (SDB-835).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AddFolderErrorItem {
    DiskNoAnswer { path: String },
    Failed { message: String },
}

impl From<crate::open_folders::FolderError> for AddFolderErrorItem {
    fn from(error: crate::open_folders::FolderError) -> Self {
        match error {
            crate::open_folders::FolderError::NoAnswer(path) => Self::DiskNoAnswer {
                path: path.display().to_string(),
            },
            other => Self::Failed {
                message: other.to_string(),
            },
        }
    }
}

impl From<String> for AddFolderErrorItem {
    fn from(message: String) -> Self {
        Self::Failed { message }
    }
}

/// One open folder.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenFolderItem {
    /// The path as it was chosen.
    pub path: String,
    /// Its canonical root: what `close_folder` takes, and what a connection's folder is.
    pub root: String,
    /// It is (inside) a repository: it has a `.spelaion` folder.
    pub repository: bool,
    /// The repository is trusted (ADR-022).
    pub trusted: bool,
    /// Its own configuration files with errors, with file:line:column: the personal layer's
    /// are `OpenFoldersItem::personal_problems`.
    pub problems: Vec<String>,
}

/// What a connection type asks for (ADR-029).
#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SafeguardsItem {
    pub confirm_execution: bool,
    pub confirm_data_changes: bool,
    /// Seconds.
    pub close_idle_after: Option<u32>,
    /// Seconds before an idle open transaction is rolled back, after a warning (ADR-081).
    pub close_idle_transaction_after: Option<u32>,
    /// Editor tabs start with auto-commit off (ADR-031).
    pub manual_commit: bool,
    /// The first write switches a tab to manual commit (ADR-031).
    pub smart_commit: bool,
    /// A person approves each agent's write (ADR-071).
    pub confirm_agent_writes: bool,
}

impl From<spelaion_config::Safeguards> for SafeguardsItem {
    fn from(s: spelaion_config::Safeguards) -> Self {
        Self {
            confirm_execution: s.confirm_execution,
            confirm_data_changes: s.confirm_data_changes,
            close_idle_after: s.close_idle_after,
            close_idle_transaction_after: s.close_idle_transaction_after,
            manual_commit: s.manual_commit,
            smart_commit: s.smart_commit,
            confirm_agent_writes: s.confirm_agent_writes,
        }
    }
}

/// The tone of a connection type's badge, from the app's fixed palette (ADR-029).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ToneItem {
    Neutral,
    Green,
    Blue,
    Amber,
    Red,
}

impl From<spelaion_config::Tone> for ToneItem {
    fn from(tone: spelaion_config::Tone) -> Self {
        use spelaion_config::Tone;
        match tone {
            Tone::Neutral => Self::Neutral,
            Tone::Green => Self::Green,
            Tone::Blue => Self::Blue,
            Tone::Amber => Self::Amber,
            Tone::Red => Self::Red,
        }
    }
}

impl From<ToneItem> for spelaion_config::Tone {
    fn from(tone: ToneItem) -> Self {
        match tone {
            ToneItem::Neutral => Self::Neutral,
            ToneItem::Green => Self::Green,
            ToneItem::Blue => Self::Blue,
            ToneItem::Amber => Self::Amber,
            ToneItem::Red => Self::Red,
        }
    }
}

/// One type as the Settings page edits it: what the personal layer says (empty texts and
/// `null` for what it leaves to the team or the built-in definition).
#[derive(Debug, Clone, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionTypeDraft {
    pub name: String,
    pub tone: Option<ToneItem>,
    pub description: String,
    pub confirm_execution: bool,
    pub confirm_data_changes: bool,
    pub close_idle_after: Option<u32>,
    /// Seconds before an idle open transaction is rolled back, after a warning (ADR-081).
    #[serde(default)]
    pub close_idle_transaction_after: Option<u32>,
    #[serde(default)]
    pub manual_commit: bool,
    #[serde(default)]
    pub smart_commit: bool,
    #[serde(default)]
    pub confirm_agent_writes: bool,
    /// Column patterns every connection of the type masks (ADR-051).
    #[serde(default)]
    pub mask_columns: Vec<String>,
    /// This user is not asked before data changes in the editor (ADR-098).
    #[serde(default)]
    pub waive_confirm_data_changes: bool,
    /// This user is not asked before every run in the editor (ADR-098).
    #[serde(default)]
    pub waive_confirm_execution: bool,
    /// This user's writes in the editor commit as they run: no smart commit (ADR-101).
    #[serde(default)]
    pub waive_smart_commit: bool,
}

impl From<&spelaion_config::ConnectionTypeConfig> for ConnectionTypeDraft {
    fn from(c: &spelaion_config::ConnectionTypeConfig) -> Self {
        let text = |v: &Option<String>| v.clone().unwrap_or_default();
        Self {
            name: text(&c.name),
            tone: c.tone.map(ToneItem::from),
            description: text(&c.description),
            confirm_execution: c.confirm_execution,
            confirm_data_changes: c.confirm_data_changes,
            close_idle_after: c.close_idle_after,
            close_idle_transaction_after: c.close_idle_transaction_after,
            manual_commit: c.manual_commit,
            smart_commit: c.smart_commit,
            confirm_agent_writes: c.confirm_agent_writes,
            mask_columns: c.mask_columns.clone(),
            waive_confirm_data_changes: c.waive_confirm_data_changes,
            waive_confirm_execution: c.waive_confirm_execution,
            waive_smart_commit: c.waive_smart_commit,
        }
    }
}

impl From<ConnectionTypeDraft> for spelaion_config::ConnectionTypeConfig {
    fn from(d: ConnectionTypeDraft) -> Self {
        let text = |v: String| Some(v).filter(|v| !v.trim().is_empty());
        Self {
            name: text(d.name),
            tone: d.tone.map(spelaion_config::Tone::from),
            description: text(d.description),
            confirm_execution: d.confirm_execution,
            confirm_data_changes: d.confirm_data_changes,
            close_idle_after: d.close_idle_after,
            close_idle_transaction_after: d.close_idle_transaction_after,
            manual_commit: d.manual_commit,
            smart_commit: d.smart_commit,
            confirm_agent_writes: d.confirm_agent_writes,
            mask_columns: d.mask_columns,
            waive_confirm_data_changes: d.waive_confirm_data_changes,
            waive_confirm_execution: d.waive_confirm_execution,
            waive_smart_commit: d.waive_smart_commit,
        }
    }
}

/// A connection type with every layer applied (ADR-029). The UI shows it; the core decides
/// what it does.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionTypeItem {
    pub id: String,
    pub name: String,
    /// The tone of its badge.
    pub tone: ToneItem,
    pub description: Option<String>,
    pub built_in: bool,
    pub team: bool,
    /// Production: every change is confirmed.
    pub production: bool,
    pub safeguards: SafeguardsItem,
    /// What the built-in and team definitions turn on: the user cannot switch it off.
    pub inherited: SafeguardsItem,
    /// The user's own definition or changes, if any.
    pub personal: Option<ConnectionTypeDraft>,
    /// Column patterns its connections mask, every layer together (ADR-051).
    pub mask_columns: Vec<String>,
    /// The team's: the user cannot remove them.
    pub inherited_mask_columns: Vec<String>,
    /// What the editor asks before a run and before applying table edits: `safeguards` with
    /// this user's waivers taken off (ADR-098).
    pub editor: SafeguardsItem,
    /// The editor's questions (ADR-098) and smart commit (ADR-101) this user turned off for
    /// themselves.
    pub waivers: WaiversItem,
    /// This user may turn its questions and smart commit off: no team defines it (ADR-098).
    pub waivable: bool,
}

/// The editor's questions (ADR-098) and smart commit (ADR-101) a user turned off on a type.
#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WaiversItem {
    pub data_changes: bool,
    pub execution: bool,
    pub smart_commit: bool,
}

/// One of the editor's questions (ADR-098), or smart commit (ADR-101), that a user may turn off
/// for themselves.
#[derive(Debug, Clone, Copy, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum WaivedQuestionItem {
    DataChanges,
    Execution,
    SmartCommit,
}

impl From<WaivedQuestionItem> for spelaion_config::WaivedQuestion {
    fn from(q: WaivedQuestionItem) -> Self {
        match q {
            WaivedQuestionItem::DataChanges => Self::DataChanges,
            WaivedQuestionItem::Execution => Self::Execution,
            WaivedQuestionItem::SmartCommit => Self::SmartCommit,
        }
    }
}

impl From<&spelaion_config::ConnectionType> for ConnectionTypeItem {
    fn from(t: &spelaion_config::ConnectionType) -> Self {
        Self {
            id: t.id.clone(),
            name: t.name.clone(),
            tone: t.tone.into(),
            description: t.description.clone(),
            built_in: t.built_in,
            team: t.team,
            production: t.is_production(),
            safeguards: t.safeguards.into(),
            inherited: t.inherited.into(),
            personal: t.personal.as_ref().map(ConnectionTypeDraft::from),
            mask_columns: t.mask_columns.clone(),
            inherited_mask_columns: t.inherited_mask_columns.clone(),
            editor: t.editor_safeguards().into(),
            waivers: WaiversItem {
                data_changes: t.waivers.data_changes,
                execution: t.waivers.execution,
                smart_commit: t.waivers.smart_commit,
            },
            waivable: t.waivable(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionItem {
    /// `prod/orders`, or `~/local` if it is personal.
    pub id: String,
    /// The folder of its identity (ADR-075): the repository's canonical root, or none for a
    /// personal connection. With `id`, what every command that takes a connection is given.
    pub folder: Option<String>,
    pub name: String,
    /// What the database is for, in the user's words; may span lines.
    pub description: Option<String>,
    /// Short labels to find the connection; filtered on in the explorer.
    pub tags: Vec<String>,
    pub engine: String,
    /// With `engine = "external"`: the engine of a plugin that is not part of SpelaionDB it
    /// uses (ADR-055). Shown as not ours wherever the connection is.
    pub external_engine: Option<String>,
    /// Presentation identifier. The base engine still drives commands.
    pub engine_mark: String,
    pub env: Option<String>,
    /// The type `env` names (ADR-029); `None` for no label or a plain one.
    pub kind: Option<ConnectionTypeItem>,
    pub folders: Vec<String>,
    pub personal: bool,
    /// The server's host name, for the explorer's search; `None` for a file database.
    pub host: Option<String>,
    pub tunnel: Option<String>,
    pub mcp_exposed: bool,
    pub history_enabled: bool,
    pub read_only: bool,
    /// Whether its engine is queried with SQL. One that is not (ADR-056) is read by the core in
    /// its own language: what the app writes SQL for is not offered on it.
    pub sql: bool,
    /// Its TLS does not check its server (SDB-395), from the file as written.
    pub tls_warning: Option<TlsWarningItem>,
    /// PostgreSQL behind a pooler (SDB-396): in transaction mode a session has no schema of
    /// its own, so the editor's schema picker is off.
    pub pooler: Option<PoolerItem>,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProcessItem {
    pub id: String,
    pub user: String,
    pub host: String,
    pub database: Option<String>,
    pub command: String,
    pub seconds: Option<String>,
    pub state: Option<String>,
    pub sql: Option<String>,
    /// `sql` is only the statement's start.
    pub sql_truncated: bool,
    pub identity: Option<String>,
    pub activity: String,
}

#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProcessTargetItem {
    pub id: String,
    pub user: String,
    pub host: String,
    pub command: String,
    pub sql: Option<String>,
    pub identity: Option<String>,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProcessSnapshotItem {
    pub own_id: String,
    pub processes: Vec<ProcessItem>,
    pub limited: bool,
}

/// One lock of the lock view (`spelaion_core::Lock`).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LockItem {
    pub session: String,
    pub object: String,
    pub lock_type: String,
    pub mode: String,
    pub granted: bool,
    #[specta(type = Option<specta_typescript::Number>)]
    pub seconds: Option<i64>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LockWaitItem {
    pub waiting: String,
    pub blocking: String,
}

/// A row of the blocking tree, in display order.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BlockingNodeItem {
    pub session: String,
    pub depth: u32,
    pub cycle: bool,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LockSnapshotItem {
    pub own_id: String,
    pub locks: Vec<LockItem>,
    /// The server has more locks or waits than these.
    pub truncated: bool,
    pub waits: Vec<LockWaitItem>,
    pub tree: Vec<BlockingNodeItem>,
}

/// One server setting, variable, status counter or property.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ServerSettingItem {
    pub name: String,
    pub value: String,
    /// `setting`, `variable`, `status` or `property`.
    pub kind: String,
    pub category: Option<String>,
    pub description: Option<String>,
    pub source: Option<String>,
}

/// A table's sizes in bytes and row estimate; any may be unknown.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TableStatsItem {
    #[specta(type = Option<specta_typescript::Number>)]
    pub total_bytes: Option<i64>,
    #[specta(type = Option<specta_typescript::Number>)]
    pub table_bytes: Option<i64>,
    #[specta(type = Option<specta_typescript::Number>)]
    pub index_bytes: Option<i64>,
    #[specta(type = Option<specta_typescript::Number>)]
    pub row_estimate: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HistoryItem {
    // Local row IDs, epoch milliseconds and counts are transported as JS numbers.
    #[specta(type = specta_typescript::Number)]
    pub id: i64,
    #[specta(type = specta_typescript::Number)]
    pub at_ms: i64,
    pub connection: String,
    /// The identity of `connection` (ADR-075): reopening the statement uses that folder's.
    pub identity: Option<ConnectionKeyItem>,
    pub statement: String,
    #[specta(type = specta_typescript::Number)]
    pub duration_ms: i64,
    #[specta(type = specta_typescript::Number)]
    pub rows: i64,
    pub outcome: HistoryOutcomeItem,
    pub database: Option<String>,
    pub pinned: bool,
}

/// How a statement of the history ended (`spelaion_core::HistoryOutcome`).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum HistoryOutcomeItem {
    Succeeded,
    Failed { error: String },
    Cancelled,
}

impl From<spelaion_core::HistoryOutcome> for HistoryOutcomeItem {
    fn from(outcome: spelaion_core::HistoryOutcome) -> Self {
        use spelaion_core::HistoryOutcome;
        match outcome {
            HistoryOutcome::Succeeded => Self::Succeeded,
            HistoryOutcome::Failed { error } => Self::Failed { error },
            HistoryOutcome::Cancelled => Self::Cancelled,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum HistoryStatusItem {
    Success,
    Error,
    Cancelled,
}

#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HistoryFilterItem {
    pub search: String,
    pub status: Option<HistoryStatusItem>,
    pub database: Option<String>,
    #[specta(type=Option<specta_typescript::Number>)]
    pub from_ms: Option<i64>,
    #[specta(type=Option<specta_typescript::Number>)]
    pub until_ms: Option<i64>,
    pub pinned: bool,
    #[specta(type=Option<specta_typescript::Number>)]
    pub through_id: Option<i64>,
}
impl From<HistoryFilterItem> for spelaion_core::HistoryFilter {
    fn from(filter: HistoryFilterItem) -> Self {
        Self {
            search: filter.search,
            status: filter.status.map(|status| match status {
                HistoryStatusItem::Success => spelaion_core::HistoryStatus::Success,
                HistoryStatusItem::Error => spelaion_core::HistoryStatus::Error,
                HistoryStatusItem::Cancelled => spelaion_core::HistoryStatus::Cancelled,
            }),
            database: filter.database,
            from_ms: filter.from_ms,
            until_ms: filter.until_ms,
            pinned: filter.pinned,
            through_id: filter.through_id,
        }
    }
}
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPageItem {
    pub entries: Vec<HistoryItem>,
    pub has_more: bool,
    #[specta(type=specta_typescript::Number)]
    pub through_id: i64,
}
#[derive(Debug, Clone, Serialize, Type)]
pub struct SnippetFolderItem {
    #[specta(type=specta_typescript::Number)]
    pub id: i64,
    pub name: String,
    pub personal: bool,
    /// The open folder whose queries it holds (its root, ADR-075); `None`: the personal ones.
    pub repository: Option<String>,
}

/// One `${name}` variable of the editor's scripts and its value (SDB-383).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct VariableItem {
    pub name: String,
    pub value: String,
}

/// The variables a script uses, in order, and the ones that have no value yet.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ScriptVariablesItem {
    pub names: Vec<String>,
    pub missing: Vec<String>,
}

/// A saved query; `connection` is empty when it was saved without one.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SnippetItem {
    #[specta(type = specta_typescript::Number)]
    pub id: i64,
    pub name: String,
    pub statement: String,
    pub connection: String,
    /// The identity of `connection` (ADR-075): opening the query uses that folder's.
    pub identity: Option<ConnectionKeyItem>,
    #[specta(type = specta_typescript::Number)]
    pub updated_ms: i64,
    /// Saved outside any repository: visible from every workspace.
    pub personal: bool,
    /// The open folder it is kept with (its root, ADR-075); `None` for a personal one.
    pub repository: Option<String>,
    #[specta(type=Option<specta_typescript::Number>)]
    pub folder_id: Option<i64>,
}

impl From<spelaion_core::Snippet> for SnippetItem {
    fn from(s: spelaion_core::Snippet) -> Self {
        Self {
            id: s.id,
            personal: s.workspace.is_empty(),
            repository: Some(s.workspace.clone()).filter(|root| !root.is_empty()),
            identity: ConnectionKeyItem::stored(&s.workspace, &s.connection),
            name: s.name,
            statement: s.statement,
            connection: s.connection,
            updated_ms: s.updated_ms,
            folder_id: s.folder_id,
        }
    }
}

impl From<spelaion_core::HistoryEntry> for HistoryItem {
    fn from(entry: spelaion_core::HistoryEntry) -> Self {
        Self {
            outcome: entry.outcome().into(),
            id: entry.id,
            at_ms: entry.at_ms,
            identity: ConnectionKeyItem::stored(&entry.workspace, &entry.connection),
            connection: entry.connection,
            statement: entry.statement,
            duration_ms: entry.duration_ms,
            rows: entry.rows,
            database: entry.database,
            pinned: entry.pinned,
        }
    }
}

/// A session made from another one (SDB-426).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum FromSessionOutcome {
    Connected {
        server_version: String,
    },
    /// The connection was edited since the source session opened and the new session needs
    /// the user (a password for another login, trust, variables): connect as a new tab does.
    ConnectAgain,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ConnectOutcome {
    Connected {
        server_version: String,
        engine_mark: Option<String>,
        /// Session setup statements that failed and were skipped (ADR-037): the connection
        /// ignores setup errors, and the tab says which.
        setup_skipped: Vec<SkippedSetupItem>,
    },
    /// The password must be asked for. `can_remember`: it can be stored in the keychain.
    PasswordRequired { can_remember: bool },
    /// The server rejected the password (or the user): it must be asked for again.
    AuthFailed { message: String, can_remember: bool },
    /// The user declined an SSH question or cancelled an authentication prompt.
    Cancelled,
    /// The repository `root` is not trusted: ask before resolving anything. With several
    /// folders open (ADR-075) it is the folder the connection reads, not always the one shown.
    Untrusted { root: String },
    /// A repository connection or tunnel is new or changed since the repository was trusted
    /// (ADR-022): show the change and ask before resolving anything.
    Changed {
        /// `connection:<id>` or `tunnel:<name>`, for `accept_change`.
        item: String,
        new: bool,
        fields: Vec<FieldChangeItem>,
        root: String,
    },
    /// The connection uses `${user.…}` variables the user has not defined (ADR-022): ask for
    /// their values, save them with `set_user_vars` and try again.
    MissingVariables { names: Vec<String> },
}

/// A session setup statement that failed and was skipped (ADR-037).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SkippedSetupItem {
    /// 1-based.
    pub index: u32,
    /// The start of the statement.
    pub statement: String,
    pub message: String,
}

impl From<spelaion_core::SkippedSetup> for SkippedSetupItem {
    fn from(skipped: spelaion_core::SkippedSetup) -> Self {
        Self {
            index: u32::try_from(skipped.index).unwrap_or(u32::MAX),
            statement: skipped.statement,
            message: skipped.message,
        }
    }
}

/// Trust status of an existing connection before opening its editor.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum EditorAccessOutcome {
    Ready,
    /// The connection's repository `root` is not trusted.
    Untrusted {
        root: String,
    },
    Changed {
        /// `connection:<id>`, for `accept_change`.
        item: String,
        new: bool,
        fields: Vec<FieldChangeItem>,
        root: String,
    },
}

/// What a repository's connection and tunnel files can start, shown before it is trusted
/// (ADR-022, ADR-076 point 7). The core builds it from the files as written; the page only
/// shows it. `unread` files did not load: with any, the list may be missing something.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryProgramsItem {
    pub programs: Vec<RepositoryProgramItem>,
    pub unread: Vec<UnreadFileItem>,
}

/// One key of a repository file that starts or names a program. Texts are the repository's,
/// bounded and with hidden characters escaped; `text` is `None` when the key is not written
/// and the kind's own program runs.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryProgramItem {
    pub file: String,
    pub key: String,
    pub kind: ProgramKindItem,
    pub text: Option<String>,
}

/// What a key makes this computer start (`spelaion_config::ProgramKind`).
#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ProgramKindItem {
    SecretCommand,
    OnePassword,
    HopCommand,
    BeforeRoute,
    Kubectl,
    Kubeconfig,
    AwsCli,
    RemoteSqlite3,
    LocalDb,
    Java,
    ExternalPlugin,
}

/// A repository connection or tunnel file that did not load.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct UnreadFileItem {
    pub file: String,
    pub problem: String,
}

impl From<spelaion_config::RepositoryPrograms> for RepositoryProgramsItem {
    fn from(list: spelaion_config::RepositoryPrograms) -> Self {
        use spelaion_config::ProgramKind;
        Self {
            programs: list
                .programs
                .into_iter()
                .map(|p| RepositoryProgramItem {
                    file: p.file,
                    key: p.key,
                    kind: match p.kind {
                        ProgramKind::SecretCommand => ProgramKindItem::SecretCommand,
                        ProgramKind::OnePassword => ProgramKindItem::OnePassword,
                        ProgramKind::HopCommand => ProgramKindItem::HopCommand,
                        ProgramKind::BeforeRoute => ProgramKindItem::BeforeRoute,
                        ProgramKind::Kubectl => ProgramKindItem::Kubectl,
                        ProgramKind::Kubeconfig => ProgramKindItem::Kubeconfig,
                        ProgramKind::AwsCli => ProgramKindItem::AwsCli,
                        ProgramKind::RemoteSqlite3 => ProgramKindItem::RemoteSqlite3,
                        ProgramKind::LocalDb => ProgramKindItem::LocalDb,
                        ProgramKind::Java => ProgramKindItem::Java,
                        ProgramKind::ExternalPlugin => ProgramKindItem::ExternalPlugin,
                    },
                    text: p.text,
                })
                .collect(),
            unread: list
                .unread
                .into_iter()
                .map(|u| UnreadFileItem {
                    file: u.file,
                    problem: u.problem,
                })
                .collect(),
        }
    }
}

/// One field of a changed repository item. Repository files hold secret references, never
/// secrets.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FieldChangeItem {
    pub field: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

impl ConnectOutcome {
    pub fn changed(root: std::path::PathBuf, change: spelaion_config::ItemChange) -> Self {
        ConnectOutcome::Changed {
            item: change.item,
            new: change.new,
            fields: change
                .fields
                .into_iter()
                .map(|f| FieldChangeItem {
                    field: f.field,
                    before: f.before,
                    after: f.after,
                })
                .collect(),
            root: root.to_string_lossy().into_owned(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ColumnItem {
    pub name: String,
    /// Common logical type (`int`, `text`, `timestamptz`…).
    pub logical: String,
    pub native_type: String,
    /// Its values are masked (ADR-051): the cells hold the mask, and one can be revealed.
    pub masked: bool,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ScriptEvent {
    /// The run was accepted, before any of its statements: the result tabs it replaced,
    /// already freed by the core (SDB-378). Paged runs also report the effective grid sort.
    RunStarted {
        closed: Vec<u32>,
        page_sort: Option<Vec<SortKeyItem>>,
    },
    /// Byte range of the statement within the script.
    StatementStarted {
        index: u32,
        start: u32,
        end: u32,
    },
    /// A result started, and where the core put its tab (SDB-378): its name, whether it is
    /// pinned, the result whose place it took (a re-run) and the ones closed to stay within
    /// the limit, all freed already.
    ResultStarted {
        index: u32,
        result: u32,
        columns: Vec<ColumnItem>,
        name: Option<String>,
        /// `name` is the one the user gave the tab it replaces (SDB-407).
        renamed: bool,
        pinned: bool,
        replaces: Option<u32>,
        closed: Vec<u32>,
    },
    Rows {
        index: u32,
        result: u32,
        total_rows: u32,
    },
    /// No more rows arrive for this result (SDB-367): whole, or cut short and why. Comes
    /// before its statement's end.
    ResultEnded {
        index: u32,
        result: u32,
        end: ResultEndItem,
    },
    Notice {
        index: u32,
        severity: String,
        message: String,
    },
    StatementFinished {
        index: u32,
        rows_affected: Option<f64>,
        elapsed_ms: f64,
        /// Until the engine's first answer.
        execution_ms: f64,
        /// Reading the rows after it.
        fetch_ms: f64,
    },
    StatementFailed {
        index: u32,
        message: String,
        code: Option<String>,
        detail: Option<String>,
        hint: Option<String>,
        /// Error position in bytes within the script, to underline it.
        script_offset: Option<u32>,
        /// How it ended: failed, cancelled or timed out (SDB-370).
        end: StatementEndItem,
    },
    /// The run waits for `answer_script_error` with this ticket (ADR-035).
    ErrorPaused {
        index: u32,
        ticket: u32,
        remaining: u32,
    },
    /// The run ended; its summary says how.
    ScriptFinished {
        summary: ScriptSummaryItem,
    },
    HistoryWarning {
        message: String,
    },
    /// A script's `@echo` line, when the run reached it (ADR-078): its text, as written. Not a
    /// statement.
    Echo {
        text: String,
    },
    /// An included file starts (ADR-078, point 7): its name, relative to the script's folder
    /// tree with `/`.
    Included {
        file: String,
    },
    /// A `@set` gave `name` a value holding a `;` outside quotes and comments (SDB-668): the
    /// rest of its line is the value, so SQL written after that `;` is not run.
    SetHoldsSemicolon {
        name: String,
    },
}

/// How far a stored result got (SDB-367), as the core says it: the page shows it and never
/// works it out from the statement's messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ResultEndItem {
    /// Rows may still arrive.
    Loading,
    /// Every row of the statement.
    Whole,
    /// The statement stopped before its last row: the rows shown are not the whole answer.
    Partial { reason: PartialReasonItem },
}

/// Why a window of rows could not be read (`fetch_window`, SDB-367).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum WindowErrorItem {
    /// The result is no longer kept: its query must run again.
    Freed { message: String },
    /// Anything else, as the core said it.
    Failed { message: String },
}

impl From<spelaion_core::ResultFreed> for WindowErrorItem {
    fn from(freed: spelaion_core::ResultFreed) -> Self {
        Self::Freed {
            message: freed.to_string(),
        }
    }
}

/// Why a connection did not open (SDB-790). A server that was not reached, from here or from the
/// end of a tunnel (SDB-800), is worded by the page, in the app's language; anything else is shown
/// as the core, the driver or the server said it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ConnectErrorItem {
    NotReached(NotReachedItem),
    BeyondTunnel(BeyondTunnelItem),
    Failed { message: String },
}

/// The server that was not reached, and why (`spelaion_core::NotReached`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct NotReachedItem {
    pub host: String,
    /// `None` when the connection names none.
    pub port: Option<u16>,
    pub why: UnreachedItem,
    /// How long it was waited for, when the connection's own limit ended it.
    pub seconds: Option<u32>,
    /// The system's own words, once.
    pub detail: Option<String>,
}

/// The server a tunnel's end could not reach (`spelaion_core::BeyondTunnel`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BeyondTunnelItem {
    pub host: String,
    /// `None` when the connection names none.
    pub port: Option<u16>,
    pub from: TunnelEndItem,
    /// What `from` answered, as it arrived.
    pub answer: String,
}

/// Who was asked to reach it (`spelaion_core::TunnelEnd`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "end", rename_all = "camelCase")]
pub enum TunnelEndItem {
    Ssh { host: String, port: Option<u16> },
    Proxy { host: String, port: Option<u16> },
    Ssm { target: String },
    Kubernetes,
}

impl From<spelaion_core::TunnelEnd> for TunnelEndItem {
    fn from(end: spelaion_core::TunnelEnd) -> Self {
        match end {
            spelaion_core::TunnelEnd::Ssh { host, port } => Self::Ssh { host, port },
            spelaion_core::TunnelEnd::Proxy { host, port } => Self::Proxy { host, port },
            spelaion_core::TunnelEnd::Ssm { target } => Self::Ssm { target },
            spelaion_core::TunnelEnd::Kubernetes => Self::Kubernetes,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum UnreachedItem {
    NameNotFound,
    Refused,
    NoRoute,
    NoAnswer,
}

impl From<spelaion_core::Unreached> for UnreachedItem {
    fn from(why: spelaion_core::Unreached) -> Self {
        match why {
            spelaion_core::Unreached::NameNotFound => Self::NameNotFound,
            spelaion_core::Unreached::Refused => Self::Refused,
            spelaion_core::Unreached::NoRoute => Self::NoRoute,
            spelaion_core::Unreached::NoAnswer => Self::NoAnswer,
        }
    }
}

impl ConnectErrorItem {
    /// For the person who connects (`OpenError::shown`), never for a log.
    pub fn opening(
        error: &spelaion_core::OpenError,
        route: &spelaion_core::RouteAddresses,
    ) -> Self {
        if let Some(problem) = error.beyond_tunnel(route) {
            return Self::BeyondTunnel(BeyondTunnelItem {
                host: problem.host,
                port: problem.port,
                from: problem.from.into(),
                answer: problem.answer,
            });
        }
        match error.not_reached(route) {
            Some(problem) => Self::NotReached(NotReachedItem {
                host: problem.host,
                port: problem.port,
                why: problem.why.into(),
                seconds: problem
                    .after
                    .map(|after| u32::try_from(after.as_secs()).unwrap_or(u32::MAX)),
                detail: problem.detail,
            }),
            None => Self::Failed {
                message: error.shown(),
            },
        }
    }

    /// The same for another database of an open connection, which goes by the same `route`.
    pub fn opening_other(
        error: &spelaion_core::OtherDatabaseError,
        route: &spelaion_core::RouteAddresses,
    ) -> Self {
        match error {
            spelaion_core::OtherDatabaseError::Open(error) => Self::opening(error, route),
            other => Self::Failed {
                message: other.shown(),
            },
        }
    }
}

impl From<String> for ConnectErrorItem {
    fn from(message: String) -> Self {
        Self::Failed { message }
    }
}

impl From<&str> for ConnectErrorItem {
    fn from(message: &str) -> Self {
        Self::Failed {
            message: message.into(),
        }
    }
}

/// Why a result was cut short.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum PartialReasonItem {
    Cancelled,
    Failed,
    TimedOut,
    ConnectionLost,
}

impl From<spelaion_core::ResultEnd> for ResultEndItem {
    fn from(end: spelaion_core::ResultEnd) -> Self {
        use spelaion_core::{PartialReason, ResultEnd};
        match end {
            ResultEnd::Loading => Self::Loading,
            ResultEnd::Whole => Self::Whole,
            ResultEnd::Partial(reason) => Self::Partial {
                reason: match reason {
                    PartialReason::Cancelled => PartialReasonItem::Cancelled,
                    PartialReason::Failed => PartialReasonItem::Failed,
                    PartialReason::TimedOut => PartialReasonItem::TimedOut,
                    PartialReason::ConnectionLost => PartialReasonItem::ConnectionLost,
                },
            },
        }
    }
}

/// How a statement that did not run to its end ended (SDB-370), as the core says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum StatementEndItem {
    Failed,
    Cancelled,
    /// It ran longer than the run's statement timeout.
    TimedOut,
}

impl From<spelaion_core::StatementEnd> for StatementEndItem {
    fn from(end: spelaion_core::StatementEnd) -> Self {
        use spelaion_core::StatementEnd;
        match end {
            StatementEnd::Failed => Self::Failed,
            StatementEnd::Cancelled => Self::Cancelled,
            StatementEnd::TimedOut => Self::TimedOut,
        }
    }
}

/// What an editor tab's session runs (SDB-370), as the core publishes it: the tab shows it and
/// never works it out from the run's events. Statements are counted from 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum RunStateItem {
    Idle,
    /// The statement runs, or is the next to.
    Running {
        statement: u32,
    },
    /// The statement failed and the run waits for `answer_script_error` with this ticket.
    Paused {
        statement: u32,
        ticket: u32,
        remaining: u32,
    },
    /// A cancel was asked for; the run has not ended yet.
    Cancelling {
        statement: u32,
    },
}

impl From<spelaion_core::RunState> for RunStateItem {
    fn from(state: spelaion_core::RunState) -> Self {
        use spelaion_core::RunState;
        match state {
            RunState::Idle => Self::Idle,
            RunState::Running { statement } => Self::Running {
                statement: u32_of(statement),
            },
            RunState::Paused {
                statement,
                ticket,
                remaining,
            } => Self::Paused {
                statement: u32_of(statement),
                ticket: u32::try_from(ticket.0).unwrap_or(u32::MAX),
                remaining: u32_of(remaining),
            },
            RunState::Cancelling { statement } => Self::Cancelling {
                statement: u32_of(statement),
            },
        }
    }
}

fn u32_of(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn millis(duration: std::time::Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// "N statements: X ok, Y failed", and where the time went (ADR-035).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ScriptSummaryItem {
    pub statements: u32,
    pub executed: u32,
    pub succeeded: u32,
    pub failed: u32,
    pub not_run: u32,
    pub stop: Option<ScriptStopItem>,
    pub execution_ms: f64,
    pub fetch_ms: f64,
    /// The statements that failed, in the order they ran (SDB-570): the first
    /// [`spelaion_core::LISTED_FAILURES`]; `failed` counts them all.
    pub failures: Vec<FailedStatementItem>,
}

/// A statement of a script that failed (SDB-570): where it is in the text that ran, in bytes,
/// the line it starts on, from 1, and its error.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FailedStatementItem {
    pub index: u32,
    pub start: u32,
    pub end: u32,
    pub line: u32,
    pub message: String,
}

impl From<spelaion_core::FailedStatement> for FailedStatementItem {
    fn from(f: spelaion_core::FailedStatement) -> Self {
        Self {
            index: u32_of(f.index),
            start: u32_of(f.start),
            end: u32_of(f.end),
            line: u32_of(f.line),
            message: f.message,
        }
    }
}

impl From<spelaion_core::ScriptSummary> for ScriptSummaryItem {
    fn from(s: spelaion_core::ScriptSummary) -> Self {
        Self {
            statements: u32_of(s.statements),
            executed: u32_of(s.executed),
            succeeded: u32_of(s.succeeded),
            failed: u32_of(s.failed),
            not_run: u32_of(s.not_run()),
            stop: s.stop.map(ScriptStopItem::from),
            execution_ms: millis(s.execution),
            fetch_ms: millis(s.fetch),
            failures: s
                .failures
                .into_iter()
                .map(FailedStatementItem::from)
                .collect(),
        }
    }
}

/// Why a run stopped before going through every statement its mode let it run.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ScriptStopItem {
    pub kind: ScriptStopKind,
    /// The statement it stopped at.
    pub index: u32,
}

#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ScriptStopKind {
    Failed,
    Cancelled,
    TransactionAborted,
    TransactionRolledBack,
    /// The session closed while the run waited for an answer.
    Closed,
    /// The connection was lost while the run waited for an answer.
    SessionLost,
}

impl From<spelaion_core::ScriptStop> for ScriptStopItem {
    fn from(stop: spelaion_core::ScriptStop) -> Self {
        use spelaion_core::ScriptStop;
        let kind = match stop {
            ScriptStop::Failed { .. } => ScriptStopKind::Failed,
            ScriptStop::Cancelled { .. } => ScriptStopKind::Cancelled,
            ScriptStop::TransactionAborted { .. } => ScriptStopKind::TransactionAborted,
            ScriptStop::TransactionRolledBack { .. } => ScriptStopKind::TransactionRolledBack,
            ScriptStop::Closed { .. } => ScriptStopKind::Closed,
            ScriptStop::SessionLost { .. } => ScriptStopKind::SessionLost,
        };
        Self {
            kind,
            index: u32_of(stop.index()),
        }
    }
}

/// What a run does when a statement fails (ADR-035).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum OnErrorItem {
    Stop,
    Continue,
    Ask,
}

impl From<OnErrorItem> for spelaion_core::OnError {
    fn from(mode: OnErrorItem) -> Self {
        match mode {
            OnErrorItem::Stop => spelaion_core::OnError::Stop,
            OnErrorItem::Continue => spelaion_core::OnError::Continue,
            OnErrorItem::Ask => spelaion_core::OnError::Ask,
        }
    }
}

impl From<spelaion_core::ScriptErrorMode> for OnErrorItem {
    fn from(mode: spelaion_core::ScriptErrorMode) -> Self {
        match mode {
            spelaion_core::ScriptErrorMode::Stop => OnErrorItem::Stop,
            spelaion_core::ScriptErrorMode::Continue => OnErrorItem::Continue,
            spelaion_core::ScriptErrorMode::Ask => OnErrorItem::Ask,
        }
    }
}

impl From<OnErrorItem> for spelaion_core::ScriptErrorMode {
    fn from(mode: OnErrorItem) -> Self {
        match mode {
            OnErrorItem::Stop => spelaion_core::ScriptErrorMode::Stop,
            OnErrorItem::Continue => spelaion_core::ScriptErrorMode::Continue,
            OnErrorItem::Ask => spelaion_core::ScriptErrorMode::Ask,
        }
    }
}

/// How one run goes: its error mode and, if set, its own statement timeout.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RunOptionsItem {
    pub on_error: OnErrorItem,
    /// Seconds; `null` for the connection's `statement_timeout`, 0 for none in this run.
    pub timeout_seconds: Option<u32>,
    /// The run's `@echo` lines and included files' names (ADR-078), as `resolve_script` gave
    /// them: none for any other run. Only shown, never a statement.
    #[serde(default)]
    pub echoes: Vec<ScriptEchoItem>,
    /// The files the run included, with the hash of what was read: the run is refused when one
    /// of them changed since (ADR-078, point 4). None for any other run.
    #[serde(default)]
    pub files: Vec<IncludedFileItem>,
}

/// What the Messages tab shows when the run reaches it (ADR-078).
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum EchoLineItem {
    /// An `@echo` line's text, as written.
    Echo { text: String },
    /// An included file starts: its name.
    Included { file: String },
    /// A `@set` gave this variable a value holding a `;` outside quotes and comments.
    SetHoldsSemicolon { name: String },
}

/// A line for the Messages tab, by the statement it comes before.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ScriptEchoItem {
    /// The statement of the resolved script it comes before (the number of statements when it
    /// comes after the last one).
    pub before: u32,
    pub line: EchoLineItem,
}

impl From<spelaion_core::ScriptEcho> for ScriptEchoItem {
    fn from(echo: spelaion_core::ScriptEcho) -> Self {
        Self {
            before: u32::try_from(echo.before).unwrap_or(u32::MAX),
            line: match echo.line {
                spelaion_core::EchoLine::Echo(text) => EchoLineItem::Echo { text },
                spelaion_core::EchoLine::Included(file) => EchoLineItem::Included { file },
                spelaion_core::EchoLine::SetHoldsSemicolon(name) => {
                    EchoLineItem::SetHoldsSemicolon { name }
                }
            },
        }
    }
}

impl From<ScriptEchoItem> for spelaion_core::ScriptEcho {
    fn from(echo: ScriptEchoItem) -> Self {
        Self {
            before: echo.before as usize,
            line: match echo.line {
                EchoLineItem::Echo { text } => spelaion_core::EchoLine::Echo(text),
                EchoLineItem::Included { file } => spelaion_core::EchoLine::Included(file),
                EchoLineItem::SetHoldsSemicolon { name } => {
                    spelaion_core::EchoLine::SetHoldsSemicolon(name)
                }
            },
        }
    }
}

/// A file a run included (ADR-078, point 7).
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct IncludedFileItem {
    /// Canonical.
    pub path: String,
    /// Relative to the script's folder tree, with `/`.
    pub name: String,
    /// SHA-256 of what was read.
    pub hash: String,
}

impl From<spelaion_core::IncludedFile> for IncludedFileItem {
    fn from(file: spelaion_core::IncludedFile) -> Self {
        Self {
            path: file.path.to_string_lossy().into_owned(),
            name: file.name,
            hash: file.hash,
        }
    }
}

impl From<IncludedFileItem> for spelaion_core::IncludedFile {
    fn from(file: IncludedFileItem) -> Self {
        Self {
            path: std::path::PathBuf::from(file.path),
            name: file.name,
            hash: file.hash,
        }
    }
}

/// Where a statement of a resolved script was written.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct StatementOriginItem {
    /// The included file, relative to the script's tree; `null` for the tab's own text.
    pub file: Option<String>,
    /// Its first line in that text, from 1.
    pub line: u32,
}

impl From<spelaion_core::StatementOrigin> for StatementOriginItem {
    fn from(origin: spelaion_core::StatementOrigin) -> Self {
        Self {
            file: origin.file,
            line: u32::try_from(origin.line).unwrap_or(u32::MAX),
        }
    }
}

/// A script the editor runs, with its client commands resolved by the core (ADR-078): the text
/// the run sends, which its guard and read-only check read, its `@echo` lines and included
/// files' names, where each statement comes from, and the files it read.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedScriptItem {
    pub text: String,
    pub echoes: Vec<ScriptEchoItem>,
    pub origins: Vec<StatementOriginItem>,
    pub files: Vec<IncludedFileItem>,
}

/// The answer to a paused run.
#[derive(Debug, Clone, Copy, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ErrorAnswerItem {
    Stop,
    Skip,
    SkipAll,
}

impl From<ErrorAnswerItem> for spelaion_core::ErrorAnswer {
    fn from(answer: ErrorAnswerItem) -> Self {
        match answer {
            ErrorAnswerItem::Stop => spelaion_core::ErrorAnswer::Stop,
            ErrorAnswerItem::Skip => spelaion_core::ErrorAnswer::Skip,
            ErrorAnswerItem::SkipAll => spelaion_core::ErrorAnswer::SkipAll,
        }
    }
}

/// How scripts run from the editor, shared by every workspace.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ScriptPreferencesItem {
    pub on_error: OnErrorItem,
    pub notify: bool,
    pub notify_after_seconds: u32,
    /// Seconds before "Run anyway" is enabled in a risky statement's confirmation.
    pub confirm_delay_seconds: u32,
    /// Roll back only a failed statement in a transaction, with a savepoint per statement
    /// (ADR-086); off by default.
    pub statement_savepoints: bool,
}

impl From<spelaion_core::ScriptPreferences> for ScriptPreferencesItem {
    fn from(p: spelaion_core::ScriptPreferences) -> Self {
        Self {
            on_error: p.on_error.into(),
            notify: p.notify,
            notify_after_seconds: p.notify_after_seconds,
            confirm_delay_seconds: p.confirm_delay_seconds,
            statement_savepoints: p.statement_savepoints,
        }
    }
}

impl From<ScriptPreferencesItem> for spelaion_core::ScriptPreferences {
    fn from(p: ScriptPreferencesItem) -> Self {
        Self {
            on_error: p.on_error.into(),
            notify: p.notify,
            notify_after_seconds: p.notify_after_seconds,
            confirm_delay_seconds: p.confirm_delay_seconds,
            statement_savepoints: p.statement_savepoints,
        }
    }
}

/// Where a run's results go (SDB-378).
#[derive(Debug, Clone, Copy, Deserialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ResultPlacementItem {
    /// In place of every result that is not pinned.
    Replace,
    /// Next to the results already there.
    NewTab,
    /// In place of this result: a re-run of its query.
    Into { result: u32 },
}

impl From<ResultPlacementItem> for spelaion_core::Placement {
    fn from(placement: ResultPlacementItem) -> Self {
        match placement {
            ResultPlacementItem::Replace => Self::Replace,
            ResultPlacementItem::NewTab => Self::NewTab,
            ResultPlacementItem::Into { result } => {
                Self::Into(spelaion_core::ResultId(result.into()))
            }
        }
    }
}

/// A result tab as the core keeps it (SDB-378).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ResultTabItem {
    pub result: u32,
    pub name: Option<String>,
    /// `name` is the one the user gave it (SDB-407).
    pub renamed: bool,
    pub pinned: bool,
}

impl From<spelaion_core::ResultTab> for ResultTabItem {
    fn from(tab: spelaion_core::ResultTab) -> Self {
        Self {
            result: result_number(tab.result),
            name: tab.name,
            renamed: tab.renamed,
            pinned: tab.pinned,
        }
    }
}

fn result_number(result: spelaion_core::ResultId) -> u32 {
    u32::try_from(result.0).unwrap_or(u32::MAX)
}

/// Follows a run's events for the UI: each one as the UI reads it, a result that starts with
/// where the core put its tab. A result nobody shows any more (its editor tab was closed) is
/// freed by the core and still announced, so the events stay in step.
pub struct RunEvents {
    results: spelaion_core::RunResults,
}

impl RunEvents {
    pub fn new(results: spelaion_core::RunResults) -> Self {
        Self { results }
    }

    /// The first event of the run: what it replaced.
    pub fn started(&self, page_sort: Option<Vec<SortKeyItem>>) -> ScriptEvent {
        ScriptEvent::RunStarted {
            page_sort,
            closed: self
                .results
                .closed()
                .iter()
                .copied()
                .map(result_number)
                .collect(),
        }
    }

    pub fn event(&mut self, event: CoreEvent) -> ScriptEvent {
        let placed = self.results.observe(&event);
        let mut event = ScriptEvent::from(event);
        if let (
            ScriptEvent::ResultStarted {
                name,
                renamed,
                pinned,
                replaces,
                closed,
                ..
            },
            Some(placed),
        ) = (&mut event, placed)
        {
            *name = placed.tab.name;
            *renamed = placed.tab.renamed;
            *pinned = placed.tab.pinned;
            *replaces = placed.replaced.map(result_number);
            *closed = placed.closed.into_iter().map(result_number).collect();
        }
        event
    }
}

impl From<CoreEvent> for ScriptEvent {
    fn from(event: CoreEvent) -> Self {
        match event {
            CoreEvent::StatementStarted { index, span } => ScriptEvent::StatementStarted {
                index: u32_of(index),
                start: u32_of(span.start),
                end: u32_of(span.end),
            },
            CoreEvent::ResultStarted {
                index,
                result,
                schema,
            } => ScriptEvent::ResultStarted {
                index: u32_of(index),
                result: u32::try_from(result.0).unwrap_or(u32::MAX),
                columns: schema
                    .columns
                    .iter()
                    .enumerate()
                    .map(|(i, c)| ColumnItem {
                        name: c.name.clone(),
                        logical: c.logical.as_str().into(),
                        native_type: c.native_type.clone(),
                        masked: spelaion_core::masking::is_masked_field(schema.arrow.field(i)),
                    })
                    .collect(),
                name: None,
                renamed: false,
                pinned: false,
                replaces: None,
                closed: Vec::new(),
            },
            CoreEvent::Rows {
                index,
                result,
                total_rows,
            } => ScriptEvent::Rows {
                index: u32_of(index),
                result: u32::try_from(result.0).unwrap_or(u32::MAX),
                total_rows: u32_of(total_rows),
            },
            CoreEvent::ResultEnded { index, result, end } => ScriptEvent::ResultEnded {
                index: u32_of(index),
                result: result_number(result),
                end: ResultEndItem::from(end),
            },
            CoreEvent::Notice { index, notice } => ScriptEvent::Notice {
                index: u32_of(index),
                severity: notice.severity,
                message: notice.message,
            },
            CoreEvent::StatementFinished {
                index,
                rows_affected,
                elapsed,
                execution,
                fetch,
            } => ScriptEvent::StatementFinished {
                index: u32_of(index),
                rows_affected: rows_affected.map(|n| n as f64),
                elapsed_ms: millis(elapsed),
                execution_ms: millis(execution),
                fetch_ms: millis(fetch),
            },
            CoreEvent::StatementFailed { index, error } => ScriptEvent::StatementFailed {
                index: u32_of(index),
                message: error.message,
                code: error.code,
                detail: error.detail,
                hint: error.hint,
                script_offset: error.script_offset.map(u32_of),
                end: error.end.into(),
            },
            CoreEvent::ErrorPaused {
                index,
                ticket,
                remaining,
            } => ScriptEvent::ErrorPaused {
                index: u32_of(index),
                ticket: u32::try_from(ticket.0).unwrap_or(u32::MAX),
                remaining: u32_of(remaining),
            },
            CoreEvent::ScriptFinished { summary, .. } => ScriptEvent::ScriptFinished {
                summary: ScriptSummaryItem::from(summary),
            },
            CoreEvent::HistoryWarning { message } => ScriptEvent::HistoryWarning { message },
        }
    }
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SchemaItem {
    pub name: String,
    pub system: bool,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ObjectItem {
    pub schema: String,
    pub name: String,
    /// `table`, `partitioned_table`, `view`, `materialized_view`, `foreign_table`, and for
    /// engines whose language is not SQL `collection`, `node_label`, `relationship_type`.
    pub kind: String,
    pub estimated_rows: Option<f64>,
    pub comment: Option<String>,
}

/// The name the UI uses for a kind of object.
pub fn object_kind_name(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Table => "table",
        ObjectKind::PartitionedTable => "partitioned_table",
        ObjectKind::View => "view",
        ObjectKind::MaterializedView => "materialized_view",
        ObjectKind::ForeignTable => "foreign_table",
        ObjectKind::Collection => "collection",
        ObjectKind::NodeLabel => "node_label",
        ObjectKind::RelationshipType => "relationship_type",
    }
}

/// Every kind of object, for reading a name back ([`object_kind_named`]).
const OBJECT_KINDS: [ObjectKind; 8] = [
    ObjectKind::Table,
    ObjectKind::PartitionedTable,
    ObjectKind::View,
    ObjectKind::MaterializedView,
    ObjectKind::ForeignTable,
    ObjectKind::Collection,
    ObjectKind::NodeLabel,
    ObjectKind::RelationshipType,
];

/// A new kind stops the build here until it is in [`OBJECT_KINDS`] too: no kind is dropped
/// silently when the UI names it back.
const _: fn(ObjectKind) = |kind| match kind {
    ObjectKind::Table
    | ObjectKind::PartitionedTable
    | ObjectKind::View
    | ObjectKind::MaterializedView
    | ObjectKind::ForeignTable
    | ObjectKind::Collection
    | ObjectKind::NodeLabel
    | ObjectKind::RelationshipType => {}
};

/// The kind of object the UI names `name`.
pub fn object_kind_named(name: &str) -> Option<ObjectKind> {
    OBJECT_KINDS
        .into_iter()
        .find(|kind| object_kind_name(*kind) == name)
}

impl From<ObjectInfo> for ObjectItem {
    fn from(o: ObjectInfo) -> Self {
        let kind = object_kind_name(o.kind);
        Self {
            schema: o.schema,
            name: o.name,
            kind: kind.into(),
            estimated_rows: o.estimated_rows.map(|n| n as f64),
            comment: o.comment,
        }
    }
}

/// The kinds of `list_schema_objects` (ADR-024): the explorer has a folder for each.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SchemaObjectKindItem {
    Function,
    Procedure,
    Aggregate,
    Sequence,
    Trigger,
    Enum,
    Domain,
    Type,
    Event,
    Synonym,
    Sink,
    Connection,
    Secret,
}

impl From<SchemaObjectKind> for SchemaObjectKindItem {
    fn from(kind: SchemaObjectKind) -> Self {
        match kind {
            SchemaObjectKind::Function => Self::Function,
            SchemaObjectKind::Procedure => Self::Procedure,
            SchemaObjectKind::Aggregate => Self::Aggregate,
            SchemaObjectKind::Sequence => Self::Sequence,
            SchemaObjectKind::Trigger => Self::Trigger,
            SchemaObjectKind::Enum => Self::Enum,
            SchemaObjectKind::Domain => Self::Domain,
            SchemaObjectKind::Type => Self::Type,
            SchemaObjectKind::Event => Self::Event,
            SchemaObjectKind::Synonym => Self::Synonym,
            SchemaObjectKind::Sink => Self::Sink,
            SchemaObjectKind::Connection => Self::Connection,
            SchemaObjectKind::Secret => Self::Secret,
        }
    }
}

impl From<SchemaObjectKindItem> for SchemaObjectKind {
    fn from(kind: SchemaObjectKindItem) -> Self {
        match kind {
            SchemaObjectKindItem::Function => Self::Function,
            SchemaObjectKindItem::Procedure => Self::Procedure,
            SchemaObjectKindItem::Aggregate => Self::Aggregate,
            SchemaObjectKindItem::Sequence => Self::Sequence,
            SchemaObjectKindItem::Trigger => Self::Trigger,
            SchemaObjectKindItem::Enum => Self::Enum,
            SchemaObjectKindItem::Domain => Self::Domain,
            SchemaObjectKindItem::Type => Self::Type,
            SchemaObjectKindItem::Event => Self::Event,
            SchemaObjectKindItem::Synonym => Self::Synonym,
            SchemaObjectKindItem::Sink => Self::Sink,
            SchemaObjectKindItem::Connection => Self::Connection,
            SchemaObjectKindItem::Secret => Self::Secret,
        }
    }
}

/// A function, sequence, trigger, type… of a schema. The UI sends it back unchanged to ask
/// for its definition.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SchemaObjectItem {
    pub schema: String,
    pub name: String,
    pub kind: SchemaObjectKindItem,
    /// A function's arguments, a trigger's table…
    pub detail: Option<String>,
    pub comment: Option<String>,
}

impl From<SchemaObject> for SchemaObjectItem {
    fn from(o: SchemaObject) -> Self {
        Self {
            schema: o.schema,
            name: o.name,
            kind: o.kind.into(),
            detail: o.detail,
            comment: o.comment,
        }
    }
}

impl From<SchemaObjectItem> for SchemaObject {
    fn from(o: SchemaObjectItem) -> Self {
        Self {
            schema: o.schema,
            name: o.name,
            kind: o.kind.into(),
            detail: o.detail,
            comment: o.comment,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ServerObjectKindItem {
    Role,
    User,
    Login,
    Tablespace,
    Extension,
    /// Materialize's clusters and their replicas (ADR-082).
    Cluster,
    ClusterReplica,
}

impl From<ServerObjectKind> for ServerObjectKindItem {
    fn from(kind: ServerObjectKind) -> Self {
        match kind {
            ServerObjectKind::Role => Self::Role,
            ServerObjectKind::User => Self::User,
            ServerObjectKind::Login => Self::Login,
            ServerObjectKind::Tablespace => Self::Tablespace,
            ServerObjectKind::Extension => Self::Extension,
            ServerObjectKind::Cluster => Self::Cluster,
            ServerObjectKind::ClusterReplica => Self::ClusterReplica,
        }
    }
}

impl From<ServerObjectKindItem> for ServerObjectKind {
    fn from(kind: ServerObjectKindItem) -> Self {
        match kind {
            ServerObjectKindItem::Role => Self::Role,
            ServerObjectKindItem::User => Self::User,
            ServerObjectKindItem::Login => Self::Login,
            ServerObjectKindItem::Tablespace => Self::Tablespace,
            ServerObjectKindItem::Extension => Self::Extension,
            ServerObjectKindItem::Cluster => Self::Cluster,
            ServerObjectKindItem::ClusterReplica => Self::ClusterReplica,
        }
    }
}

/// A role, login, tablespace, extension or cluster: outside every schema (ADR-024). The UI
/// sends it back unchanged to ask for its definition (ADR-082).
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ServerObjectItem {
    pub name: String,
    pub kind: ServerObjectKindItem,
    pub detail: Option<String>,
    /// Built into the engine: shown only with "Show system objects".
    pub system: bool,
    /// The core says this kind may have a definition: the explorer offers to open it.
    pub has_definition: bool,
}

impl From<ServerObject> for ServerObjectItem {
    fn from(o: ServerObject) -> Self {
        Self {
            name: o.name,
            has_definition: o.kind.has_definition(),
            kind: o.kind.into(),
            detail: o.detail,
            system: o.system,
        }
    }
}

impl From<ServerObjectItem> for ServerObject {
    fn from(o: ServerObjectItem) -> Self {
        Self {
            name: o.name,
            kind: o.kind.into(),
            detail: o.detail,
            system: o.system,
        }
    }
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ColumnDetails {
    pub name: String,
    pub native_type: String,
    pub nullable: bool,
    pub default: Option<String>,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TableDetails {
    pub columns: Vec<ColumnDetails>,
    pub primary_key: Vec<String>,
    pub constraints: Vec<ConstraintDetails>,
    pub foreign_keys: Vec<ForeignKeyDetails>,
    pub indexes: Vec<IndexDetails>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ConstraintKindItem {
    PrimaryKey,
    Unique,
    Check,
}

impl From<ConstraintKindItem> for ConstraintKind {
    fn from(kind: ConstraintKindItem) -> Self {
        match kind {
            ConstraintKindItem::PrimaryKey => Self::PrimaryKey,
            ConstraintKindItem::Unique => Self::Unique,
            ConstraintKindItem::Check => Self::Check,
        }
    }
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ConstraintDetails {
    /// None where the engine keeps no name (SQLite's primary key).
    pub name: Option<String>,
    pub kind: ConstraintKindItem,
    pub columns: Vec<String>,
    pub definition: String,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ForeignKeyDetails {
    pub name: String,
    pub columns: Vec<String>,
    pub referenced_schema: String,
    pub referenced_table: String,
    pub referenced_columns: Vec<String>,
}

/// Which way a foreign key goes from a table (see `spelaion_core::KeyDirection`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum KeyDirectionItem {
    Outgoing,
    Incoming,
}

impl From<spelaion_core::KeyDirection> for KeyDirectionItem {
    fn from(direction: spelaion_core::KeyDirection) -> Self {
        match direction {
            spelaion_core::KeyDirection::Outgoing => Self::Outgoing,
            spelaion_core::KeyDirection::Incoming => Self::Incoming,
        }
    }
}

impl From<KeyDirectionItem> for spelaion_core::KeyDirection {
    fn from(direction: KeyDirectionItem) -> Self {
        match direction {
            KeyDirectionItem::Outgoing => Self::Outgoing,
            KeyDirectionItem::Incoming => Self::Incoming,
        }
    }
}

/// A foreign key seen from a table: its own (outgoing) or another table's that points to it
/// A property of a relation from the catalog (SDB-393): `name` is one of the driver contract's
/// `property` names (`owner`, `tablespace`, `engine`…) or the engine's own word.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ObjectPropertyItem {
    pub name: String,
    pub value: String,
}

impl From<spelaion_driver_api::ObjectProperty> for ObjectPropertyItem {
    fn from(p: spelaion_driver_api::ObjectProperty) -> Self {
        Self {
            name: p.name,
            value: p.value,
        }
    }
}

/// A relation's comment and its properties (SDB-393).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ObjectPropertiesItem {
    pub comment: Option<String>,
    pub properties: Vec<ObjectPropertyItem>,
}

/// How a table is partitioned, and its partitions (SDB-393).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PartitioningItem {
    pub method: String,
    pub key: String,
    pub partitions: Vec<PartitionItem>,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PartitionItem {
    pub schema: String,
    pub name: String,
    pub bound: Option<String>,
    pub estimated_rows: Option<f64>,
    pub subpartitioned: bool,
}

impl From<spelaion_driver_api::Partitioning> for PartitioningItem {
    fn from(p: spelaion_driver_api::Partitioning) -> Self {
        Self {
            method: p.method,
            key: p.key,
            partitions: p
                .partitions
                .into_iter()
                .map(|part| PartitionItem {
                    schema: part.schema,
                    name: part.name,
                    bound: part.bound,
                    estimated_rows: part.estimated_rows.map(|n| n as f64),
                    subpartitioned: part.subpartitioned,
                })
                .collect(),
        }
    }
}

/// What a dependency is.
#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum DependencyKindItem {
    Table,
    View,
    MaterializedView,
    Function,
    Procedure,
    Trigger,
    ForeignKey,
    Sequence,
    Type,
    Index,
    Other,
}

impl From<spelaion_driver_api::DependencyKind> for DependencyKindItem {
    fn from(kind: spelaion_driver_api::DependencyKind) -> Self {
        use spelaion_driver_api::DependencyKind as K;
        match kind {
            K::Table => Self::Table,
            K::View => Self::View,
            K::MaterializedView => Self::MaterializedView,
            K::Function => Self::Function,
            K::Procedure => Self::Procedure,
            K::Trigger => Self::Trigger,
            K::ForeignKey => Self::ForeignKey,
            K::Sequence => Self::Sequence,
            K::Type => Self::Type,
            K::Index => Self::Index,
            K::Other => Self::Other,
        }
    }
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DependencyItem {
    pub schema: String,
    pub name: String,
    pub kind: DependencyKindItem,
    pub detail: Option<String>,
}

/// What a relation uses and what uses it; `untracked` are the kinds the engine does not record
/// (SDB-393).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DependenciesItem {
    pub uses: Vec<DependencyItem>,
    pub used_by: Vec<DependencyItem>,
    pub untracked: Vec<DependencyKindItem>,
}

impl From<spelaion_driver_api::Dependencies> for DependenciesItem {
    fn from(d: spelaion_driver_api::Dependencies) -> Self {
        let item = |d: spelaion_driver_api::DependencyInfo| DependencyItem {
            schema: d.schema,
            name: d.name,
            kind: d.kind.into(),
            detail: d.detail,
        };
        Self {
            uses: d.uses.into_iter().map(item).collect(),
            used_by: d.used_by.into_iter().map(item).collect(),
            untracked: d.untracked.into_iter().map(Into::into).collect(),
        }
    }
}

/// (incoming). `schema` and `table` are the other table.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TableKeyItem {
    pub direction: KeyDirectionItem,
    pub name: String,
    pub schema: String,
    pub table: String,
    /// This table's columns, in the key's order.
    pub columns: Vec<String>,
    /// The other table's columns, in the same order.
    pub other_columns: Vec<String>,
}

impl From<spelaion_core::TableKey> for TableKeyItem {
    fn from(key: spelaion_core::TableKey) -> Self {
        Self {
            direction: key.direction.into(),
            name: key.name,
            schema: key.schema,
            table: key.table,
            columns: key.columns,
            other_columns: key.other_columns,
        }
    }
}

/// The key the UI wants to follow, by name: the core looks its columns up in the catalog.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct KeyRefItem {
    pub direction: KeyDirectionItem,
    pub schema: String,
    pub table: String,
    pub name: String,
}

impl From<KeyRefItem> for spelaion_core::KeyRef {
    fn from(key: KeyRefItem) -> Self {
        Self {
            direction: key.direction.into(),
            schema: key.schema,
            table: key.table,
            name: key.name,
        }
    }
}

/// Where a followed key leads: a table data tab of `schema.table` with the core's `filter`.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct KeyTargetItem {
    pub schema: String,
    pub table: String,
    pub filter: String,
}

impl From<spelaion_core::KeyTarget> for KeyTargetItem {
    fn from(target: spelaion_core::KeyTarget) -> Self {
        Self {
            schema: target.schema,
            table: target.table,
            filter: target.filter,
        }
    }
}

/// One key of a row in the references panel: where it leads and its first rows (as text,
/// `None` for NULL); or the column that is NULL in this row (it references nothing through
/// this key); or why it could not be read.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RowReferenceItem {
    pub key: TableKeyItem,
    pub target: Option<KeyTargetItem>,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    pub more: bool,
    pub null_column: Option<String>,
    pub error: Option<String>,
}

impl From<spelaion_core::RowReference> for RowReferenceItem {
    fn from(reference: spelaion_core::RowReference) -> Self {
        let empty = Self {
            key: reference.key.into(),
            target: None,
            columns: Vec::new(),
            rows: Vec::new(),
            more: false,
            null_column: None,
            error: None,
        };
        match reference.outcome {
            spelaion_core::ReferenceOutcome::Rows(target, rows) => Self {
                target: Some(target.into()),
                columns: rows.columns,
                rows: rows.rows,
                more: rows.more,
                ..empty
            },
            spelaion_core::ReferenceOutcome::Null { column } => Self {
                null_column: Some(column),
                ..empty
            },
            spelaion_core::ReferenceOutcome::Failed(error) => Self {
                error: Some(error),
                ..empty
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct IndexDetails {
    pub name: String,
    pub unique: bool,
    pub primary: bool,
    /// `CREATE INDEX …` as the engine writes it (or a comment for SQLite's automatic ones).
    pub definition: String,
}

/// The table whose foreign keys a query's result follows (SDB-93), as the core matched it.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct KeyTableItem {
    pub schema: String,
    pub name: String,
    pub primary_key: Vec<String>,
}

/// A query result's table, if its rows are matched to one, and whether they can be edited
/// (ADR-099, point 8): both from one catalog read.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct QueryTableItem {
    pub table: Option<KeyTableItem>,
    pub editability: EditabilityItem,
}

/// Whether the page may offer to edit a result's rows, as the core decides it (ADR-099).
#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum EditabilityItem {
    Editable,
    ReadOnly { reason: ReadOnlyReasonItem },
}

/// Why a result's rows cannot be edited: `spelaion_core::ReadOnlyReason`.
#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ReadOnlyReasonItem {
    ConnectionReadOnly,
    SessionReadOnly,
    StandardReading,
    QueryOnEngine,
    NotOneTable,
    TableNotCertain,
    NotATable,
    NoPrimaryKey,
    KeyNotInResult,
    NotTableColumns,
    OtherSource,
    TableChanged,
}

impl From<spelaion_core::Editability> for EditabilityItem {
    fn from(editability: spelaion_core::Editability) -> Self {
        match editability {
            spelaion_core::Editability::Editable => Self::Editable,
            spelaion_core::Editability::ReadOnly(reason) => Self::ReadOnly {
                reason: reason.into(),
            },
        }
    }
}

impl From<spelaion_core::ReadOnlyReason> for ReadOnlyReasonItem {
    fn from(reason: spelaion_core::ReadOnlyReason) -> Self {
        use spelaion_core::ReadOnlyReason as R;
        match reason {
            R::ConnectionReadOnly => Self::ConnectionReadOnly,
            R::SessionReadOnly => Self::SessionReadOnly,
            R::StandardReading => Self::StandardReading,
            R::QueryOnEngine => Self::QueryOnEngine,
            R::NotOneTable => Self::NotOneTable,
            R::TableNotCertain => Self::TableNotCertain,
            R::NotATable => Self::NotATable,
            R::NoPrimaryKey => Self::NoPrimaryKey,
            R::KeyNotInResult => Self::KeyNotInResult,
            R::NotTableColumns => Self::NotTableColumns,
            R::OtherSource => Self::OtherSource,
            R::TableChanged => Self::TableChanged,
        }
    }
}

/// Where rows copied as UPDATE statements come from (SDB-388): a table data tab's table, or
/// the statement a query's result came from. The core decides the table and its key.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum UpdateSourceItem {
    Table { schema: String, name: String },
    Query { sql: String },
}

impl From<UpdateSourceItem> for spelaion_core::UpdateSource {
    fn from(item: UpdateSourceItem) -> Self {
        match item {
            UpdateSourceItem::Table { schema, name } => Self::Table { schema, name },
            UpdateSourceItem::Query { sql } => Self::Query { sql },
        }
    }
}

/// The line break between copied rows.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum RowDelimiterItem {
    Lf,
    CrLf,
}

/// "Copy special…" options, which are also the copy defaults (SDB-388). The core checks
/// them: `delimiter` is one character, `quote` one or none (empty: never quoted).
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CopySpecialItem {
    pub delimiter: String,
    pub quote: String,
    pub row_delimiter: RowDelimiterItem,
    pub null_text: String,
    pub header: bool,
    pub row_numbers: bool,
}

impl From<spelaion_core::CopySpecial> for CopySpecialItem {
    fn from(options: spelaion_core::CopySpecial) -> Self {
        Self {
            delimiter: options.delimiter.to_string(),
            quote: options.quote.map(String::from).unwrap_or_default(),
            row_delimiter: match options.row_delimiter {
                spelaion_core::RowDelimiter::Lf => RowDelimiterItem::Lf,
                spelaion_core::RowDelimiter::CrLf => RowDelimiterItem::CrLf,
            },
            null_text: options.null_text,
            header: options.header,
            row_numbers: options.row_numbers,
        }
    }
}

impl CopySpecialItem {
    /// The options as the core reads them, checked (`CopySpecial::check`).
    pub fn into_options(self) -> Result<spelaion_core::CopySpecial, String> {
        let one = |text: &str, what: &str| {
            let mut chars = text.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => Ok(c),
                _ => Err(format!("the {what} is one character")),
            }
        };
        let options = spelaion_core::CopySpecial {
            delimiter: one(&self.delimiter, "delimiter")?,
            quote: if self.quote.is_empty() {
                None
            } else {
                Some(one(&self.quote, "quote")?)
            },
            row_delimiter: match self.row_delimiter {
                RowDelimiterItem::Lf => spelaion_core::RowDelimiter::Lf,
                RowDelimiterItem::CrLf => spelaion_core::RowDelimiter::CrLf,
            },
            null_text: self.null_text,
            header: self.header,
            row_numbers: self.row_numbers,
        };
        options.check()?;
        Ok(options)
    }
}

impl From<TableInfo> for TableDetails {
    fn from(t: TableInfo) -> Self {
        Self {
            columns: t
                .columns
                .into_iter()
                .map(|c| ColumnDetails {
                    name: c.name,
                    native_type: c.native_type,
                    nullable: c.nullable,
                    default: c.default,
                    comment: c.comment,
                })
                .collect(),
            primary_key: t.primary_key,
            constraints: t
                .constraints
                .into_iter()
                .map(|c| ConstraintDetails {
                    name: c.name,
                    kind: match c.kind {
                        ConstraintKind::PrimaryKey => ConstraintKindItem::PrimaryKey,
                        ConstraintKind::Unique => ConstraintKindItem::Unique,
                        ConstraintKind::Check => ConstraintKindItem::Check,
                    },
                    columns: c.columns,
                    definition: c.definition,
                })
                .collect(),
            foreign_keys: t
                .foreign_keys
                .into_iter()
                .map(|fk| ForeignKeyDetails {
                    name: fk.name,
                    columns: fk.columns,
                    referenced_schema: fk.referenced_schema,
                    referenced_table: fk.referenced_table,
                    referenced_columns: fk.referenced_columns,
                })
                .collect(),
            indexes: t
                .indexes
                .into_iter()
                .map(|i| IndexDetails {
                    name: i.name,
                    unique: i.unique,
                    primary: i.primary,
                    definition: i.definition,
                })
                .collect(),
        }
    }
}

/// An editor session's connection is gone (ADR-028): the tab shows it and offers to
/// reconnect. Nothing was re-run.
#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct SessionLost {
    pub session: String,
    pub reason: String,
    /// Closed by its connection type after this many seconds idle (ADR-029), not lost.
    pub idle_seconds: Option<u32>,
    /// A transaction was open when it was lost: the server rolls back what was not committed
    /// (ADR-031).
    pub open_transaction: bool,
}

/// An editor tab's transaction, as the core keeps it (ADR-031, ADR-060): its state, and the
/// core's answers to what the controls ask. The UI only shows it and derives nothing.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TransactionStatusItem {
    /// The tab does not follow its transaction (not an editor tab, or an engine that cannot
    /// tell): it only runs in auto-commit.
    NotFollowed,
    Followed {
        commit: CommitModeItem,
        transaction: TransactionPhaseItem,
        /// The connection type's smart commit.
        smart_commit: bool,
        /// Commit and Rollback apply: a transaction is open, also one that failed.
        in_transaction: bool,
        /// Auto-commit cannot be turned on now: commit or roll back first.
        auto_commit_locked: bool,
        /// Commit and Rollback are shown: in manual commit, or while a transaction is open.
        end_actions_shown: bool,
    },
}

/// How a followed tab commits.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum CommitModeItem {
    /// Each statement commits as it runs.
    Auto,
    /// Changes wait for Commit, as the user or the connection type chose.
    Manual,
    /// Smart commit turned manual commit on: it ends with the transaction.
    SmartSwitched,
}

/// Whether a transaction is open, as the driver last said.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TransactionPhaseItem {
    Idle,
    /// Open with work a Commit would keep; `statements` run in it.
    Open {
        statements: u32,
        idle_rollback: IdleRollbackItem,
    },
    /// Open, but the engine will only roll it back.
    Failed {
        statements: u32,
        idle_rollback: IdleRollbackItem,
    },
}

/// Where an open transaction stands with its connection type's idle rollback (ADR-081).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum IdleRollbackItem {
    /// No warning.
    #[default]
    NotDue,
    /// The tab is warned: rolled back at `at_ms` (milliseconds since the Unix epoch) unless
    /// the session is used.
    Warned { at_ms: f64 },
}

impl From<spelaion_core::IdleRollback> for IdleRollbackItem {
    fn from(idle: spelaion_core::IdleRollback) -> Self {
        match idle {
            spelaion_core::IdleRollback::NotDue => Self::NotDue,
            spelaion_core::IdleRollback::Warned { at } => Self::Warned {
                at_ms: at
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0.0, |d| d.as_millis() as f64),
            },
        }
    }
}

/// An editor tab's idle transaction was rolled back, as its connection type asks (ADR-081).
/// Sent once; the tab says it in its messages.
#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct IdleTransactionRolledBack {
    pub session: String,
    /// The connection type's time, in seconds.
    pub after_seconds: u32,
    /// Statements run in the transaction that were undone.
    pub statements: u32,
}

impl From<spelaion_core::TransactionLifecycle> for TransactionStatusItem {
    fn from(lifecycle: spelaion_core::TransactionLifecycle) -> Self {
        use spelaion_core::{CommitMode, TransactionLifecycle, TransactionPhase};
        match lifecycle {
            TransactionLifecycle::NotFollowed => Self::NotFollowed,
            TransactionLifecycle::Followed { commit, phase } => Self::Followed {
                commit: match commit {
                    CommitMode::Auto { .. } => CommitModeItem::Auto,
                    CommitMode::Manual { .. } => CommitModeItem::Manual,
                    CommitMode::SmartSwitched => CommitModeItem::SmartSwitched,
                },
                transaction: match phase {
                    TransactionPhase::Idle => TransactionPhaseItem::Idle,
                    TransactionPhase::Open { statements, idle } => TransactionPhaseItem::Open {
                        statements,
                        idle_rollback: idle.into(),
                    },
                    TransactionPhase::Failed { statements, idle } => TransactionPhaseItem::Failed {
                        statements,
                        idle_rollback: idle.into(),
                    },
                },
                smart_commit: lifecycle.smart_commit(),
                in_transaction: lifecycle.in_transaction(),
                auto_commit_locked: lifecycle.auto_commit_locked(),
                end_actions_shown: lifecycle.end_actions_shown(),
            },
        }
    }
}

impl From<spelaion_core::TransactionStatus> for TransactionStatusItem {
    fn from(status: spelaion_core::TransactionStatus) -> Self {
        status.lifecycle().into()
    }
}

/// What a Commit or Rollback said.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TransactionOutcomeItem {
    pub status: TransactionStatusItem,
    pub notices: Vec<NoticeItem>,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct NoticeItem {
    pub severity: String,
    pub message: String,
}

impl From<spelaion_core::TransactionOutcome> for TransactionOutcomeItem {
    fn from(o: spelaion_core::TransactionOutcome) -> Self {
        Self {
            status: o.status.into(),
            notices: o
                .notices
                .into_iter()
                .map(|n| NoticeItem {
                    severity: n.severity,
                    message: n.message,
                })
                .collect(),
        }
    }
}

/// An editor tab's transaction changed: after a statement, a Commit, a Rollback or the
/// auto-commit toggle (ADR-031).
#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct TransactionChanged {
    pub session: String,
    pub status: TransactionStatusItem,
}

/// An editor tab's run state changed (SDB-370): sent only when it changes.
#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct RunChanged {
    pub session: String,
    pub state: RunStateItem,
}

/// The window was asked to close while sessions are open: the UI calls `quit_asking`, looks for
/// work that quitting would lose and calls `quit_app` or `quit_cancelled` (ADR-031).
#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
pub struct QuitRequested {}

/// A dialog nobody waits for any more (the connection test that asked was stopped, or
/// the answer took too long): the UI closes it.
#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct InteractionClosed {
    pub id: u32,
}

/// Dialog the tunnel needs to show. The UI answers with `answer_interaction`.
#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct InteractionRequest {
    pub id: u32,
    pub request: InteractionKind,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum InteractionKind {
    UnknownHost {
        hop: u32,
        host: String,
        port: u32,
        algorithm: String,
        fingerprint: String,
    },
    Secret {
        title: String,
        prompt: String,
        echo: bool,
        label: SecretLabel,
    },
}

/// Structured context for our own prompts; remote SSH challenges stay verbatim.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SecretLabel {
    /// `can_remember`: the dialog offers "Remember in the system keychain" (ADR-090).
    KeyPassphrase {
        path: String,
        retry: bool,
        can_remember: bool,
    },
    Password {
        user: String,
        host: String,
    },
    ProxyPassword {
        user: String,
        host: String,
    },
    Challenge {
        host: String,
        instructions: String,
    },
}

/// One engine in the "add connection" picker. `available`: it has a driver and can be used.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct EngineItem {
    pub id: String,
    pub name: String,
    /// The engine its connections are saved as (`postgres` for CockroachDB, SDB-169): the
    /// same as `id` except for a server reached through another engine's protocol. `None`
    /// while it is only planned.
    pub engine: Option<String>,
    /// What a new connection of a kind starts from: its server's usual user and database.
    pub default_user: Option<String>,
    pub default_database: Option<String>,
    /// For a file engine whose files have users of their own (H2, HSQLDB, SDB-544): the
    /// administrator a connection without a user logs in as. The form offers such a file an
    /// optional user and password; `None` for every other engine.
    pub file_admin: Option<String>,
    /// `relational`, `analytical` or `nosql`.
    pub category: String,
    /// `network`, `file` or `folder` (a folder of files read through DuckDB, SDB-316).
    pub access: String,
    pub default_port: Option<u16>,
    pub available: bool,
    /// A session has a schema of its own the connection can choose (ADR-037).
    pub session_schema: bool,
    /// Isolation levels a session can be set to (`read-committed`…); empty for one level.
    pub isolation_levels: Vec<String>,
    /// Queried with SQL. An engine that is not (ADR-056) has no read-only mode, no agents and no
    /// session setup yet: the form does not offer them.
    pub sql: bool,
    /// The core has a read barrier for this engine, so the form offers read-only connections and
    /// agents (`has_read_barrier`): not on an engine that is not SQL, libSQL or Flight SQL. On
    /// Oracle the form's note says what the database must have (ADR-092, SDB-477).
    pub read_barrier: bool,
    /// Agents' writes can run on this engine (`runs_agent_writes`): the form offers them only
    /// here, and says they are not available on the others.
    pub agent_writes: bool,
    /// The core reads this engine's SQL as standard SQL, having no dialect of its own for it
    /// (`Engine::reads_as_standard_sql`, ADR-079): the form says so next to its safety sentence.
    pub standard_reading: bool,
    /// For an engine of a plugin the user added (ADR-055): its name as connections give it
    /// (`external_engine`); `engine` is then `external`.
    pub external_engine: Option<String>,
    /// For such an engine: whose plugin serves it. It is not part of SpelaionDB, and the
    /// picker says so.
    pub not_ours: Option<NotOursItem>,
}

/// The plugin, not part of SpelaionDB, that serves an engine (ADR-055, point 5): what the app
/// shows wherever that engine appears.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct NotOursItem {
    pub plugin: String,
    pub version: String,
    /// Who it says it is from.
    pub author: String,
    /// Why its engine does not open now, in the core's words (its file changed, or is missing).
    pub refused: Option<String>,
}

impl EngineItem {
    /// An engine of a plugin the user added: no read-only mode, nothing for agents, and said to
    /// be not ours (ADR-041, ADR-055).
    pub fn of_external(engine: &spelaion_core::plugins::external::ExternalEngine) -> Option<Self> {
        let manifest = engine.plugin.manifest.as_ref()?;
        Some(Self {
            id: format!("external:{}", manifest.engine),
            name: manifest.engine_label.clone(),
            engine: Some(spelaion_config::Engine::External.as_str().into()),
            default_user: None,
            default_database: None,
            file_admin: None,
            category: "external".into(),
            access: "network".into(),
            default_port: None,
            available: engine.plugin.refusal().is_none(),
            session_schema: false,
            isolation_levels: Vec::new(),
            sql: engine.dialect.is_sql(),
            read_barrier: false,
            agent_writes: false,
            // Standard SQL unless its manifest names one of the core's dialects (ADR-041).
            standard_reading: manifest
                .dialect
                .as_deref()
                .and_then(spelaion_config::Engine::parse)
                .unwrap_or(spelaion_config::Engine::External)
                .reads_as_standard_sql(),
            external_engine: Some(manifest.engine.clone()),
            not_ours: Some(NotOursItem {
                plugin: manifest.name.clone(),
                version: manifest.version.clone(),
                author: manifest.author.clone(),
                refused: engine.plugin.refusal(),
            }),
        })
    }
}

impl From<spelaion_core::EngineInfo> for EngineItem {
    fn from(info: spelaion_core::EngineInfo) -> Self {
        Self {
            id: info.id.into(),
            name: info.name.into(),
            engine: info.engine.map(|engine| engine.as_str().to_string()),
            default_user: info.default_user.map(str::to_string),
            default_database: info.default_database.map(str::to_string),
            file_admin: info
                .engine
                .filter(|engine| engine.file_has_users())
                .and_then(spelaion_core::jdbc::default_user)
                .map(str::to_string),
            category: info.category.as_str().into(),
            access: match info.access {
                spelaion_core::EngineAccess::Network => "network",
                spelaion_core::EngineAccess::File => "file",
                spelaion_core::EngineAccess::Folder => "folder",
            }
            .into(),
            default_port: info.default_port,
            available: info.engine.is_some(),
            session_schema: info.engine.is_some_and(|e| e.has_session_schema()),
            sql: info.engine.is_none_or(|e| e.is_sql()),
            read_barrier: info.engine.is_none_or(spelaion_core::has_read_barrier),
            agent_writes: info.engine.is_some_and(spelaion_core::runs_agent_writes),
            standard_reading: info
                .engine
                .is_some_and(spelaion_config::Engine::reads_as_standard_sql),
            external_engine: None,
            not_ours: None,
            isolation_levels: info
                .engine
                .map(|engine| {
                    spelaion_config::IsolationLevel::ALL
                        .into_iter()
                        .filter(|level| level.available_on(engine))
                        .map(|level| level.as_str().to_string())
                        .collect()
                })
                .unwrap_or_default(),
        }
    }
}

/// A tunnel (a network profile) that a new connection can use.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TunnelItem {
    pub name: String,
    pub personal: bool,
    /// The open folder a repository profile belongs to (its root, as `OpenFolderItem::root`
    /// names it), for the profile editor to open it there (ADR-075); `None` for a personal one.
    pub repository: Option<String>,
    /// A Kubernetes profile (ADR-050): what it sets, for the Kubernetes tab to show; `None`
    /// for an SSH one (hops, a proxy, or both).
    pub kubernetes: Option<KubernetesDraftItem>,
}

/// The open folder a repository profile loaded in `config` belongs to; `None` for a personal one.
fn profile_repository(
    config: &spelaion_config::Config,
    entry: &spelaion_config::TunnelEntry,
) -> Option<String> {
    (entry.source == spelaion_config::Source::Workspace)
        .then(|| spelaion_config::repository_scope(config))
}

impl TunnelItem {
    /// `entry` as loaded in `config`, the folder's configuration it comes from.
    pub fn of(config: &spelaion_config::Config, entry: &spelaion_config::TunnelEntry) -> Self {
        Self {
            name: entry.name.clone(),
            personal: entry.source == spelaion_config::Source::User,
            repository: profile_repository(config, entry),
            kubernetes: entry.file.kubernetes.as_ref().map(|k| KubernetesDraftItem {
                context: k.context.clone().unwrap_or_default(),
                namespace: k.namespace.clone().unwrap_or_default(),
                resource: k.resource.clone().unwrap_or_default(),
                kubeconfig: k.kubeconfig.clone().unwrap_or_default(),
                kubectl: k.kubectl.clone().unwrap_or_default(),
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum PasswordMode {
    None,
    Keychain,
    Prompt,
    Env,
    /// A reference the form cannot build (`op://…`, `cmd:…`, `keychain:<name>`), kept as is.
    Other,
    /// Short-lived tokens from a cloud provider's CLI (ADR-022).
    AwsRds,
    AzureAd,
    GoogleCloudSql,
}

impl PasswordMode {
    fn cloud_token(self) -> Option<spelaion_config::CloudToken> {
        use spelaion_config::CloudToken;
        match self {
            PasswordMode::AwsRds => Some(CloudToken::AwsRds),
            PasswordMode::AzureAd => Some(CloudToken::AzureAd),
            PasswordMode::GoogleCloudSql => Some(CloudToken::GoogleCloudSql),
            PasswordMode::None
            | PasswordMode::Keychain
            | PasswordMode::Prompt
            | PasswordMode::Env
            | PasswordMode::Other => None,
        }
    }

    fn from_cloud_token(token: spelaion_config::CloudToken) -> Self {
        use spelaion_config::CloudToken;
        match token {
            CloudToken::AwsRds => PasswordMode::AwsRds,
            CloudToken::AzureAd => PasswordMode::AzureAd,
            CloudToken::GoogleCloudSql => PasswordMode::GoogleCloudSql,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum TlsModeItem {
    Disable,
    Prefer,
    Require,
    VerifyCa,
    VerifyFull,
}

impl From<spelaion_config::TlsModeConfig> for TlsModeItem {
    fn from(mode: spelaion_config::TlsModeConfig) -> Self {
        use spelaion_config::TlsModeConfig;
        match mode {
            TlsModeConfig::Disable => Self::Disable,
            TlsModeConfig::Prefer => Self::Prefer,
            TlsModeConfig::Require => Self::Require,
            TlsModeConfig::VerifyCa => Self::VerifyCa,
            TlsModeConfig::VerifyFull => Self::VerifyFull,
        }
    }
}

/// What agents may do on a connection (`[mcp] writes`, ADR-019 and ADR-071).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum AgentWritesItem {
    /// Only read.
    Deny,
    /// Write once a person approves each write in the app.
    Confirm,
    /// Read and write, unattended.
    Allow,
}

impl From<spelaion_config::WritePolicy> for AgentWritesItem {
    fn from(policy: spelaion_config::WritePolicy) -> Self {
        match policy {
            spelaion_config::WritePolicy::Deny => Self::Deny,
            spelaion_config::WritePolicy::Confirm => Self::Confirm,
            spelaion_config::WritePolicy::Allow => Self::Allow,
        }
    }
}

impl From<AgentWritesItem> for spelaion_config::WritePolicy {
    fn from(item: AgentWritesItem) -> Self {
        match item {
            AgentWritesItem::Deny => Self::Deny,
            AgentWritesItem::Confirm => Self::Confirm,
            AgentWritesItem::Allow => Self::Allow,
        }
    }
}

/// A PostgreSQL connection's pooler (SDB-396).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum PoolerItem {
    Session,
    Transaction,
}

impl From<spelaion_config::PoolerMode> for PoolerItem {
    fn from(mode: spelaion_config::PoolerMode) -> Self {
        match mode {
            spelaion_config::PoolerMode::Session => Self::Session,
            spelaion_config::PoolerMode::Transaction => Self::Transaction,
        }
    }
}

impl From<PoolerItem> for spelaion_config::PoolerMode {
    fn from(mode: PoolerItem) -> Self {
        match mode {
            PoolerItem::Session => Self::Session,
            PoolerItem::Transaction => Self::Transaction,
        }
    }
}

/// What a pasted connection URL fills in the form. The password goes only to the form's
/// password field, like a typed one.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct UrlFields {
    pub engine: String,
    pub host: String,
    pub port: Option<u16>,
    pub database: String,
    pub user: String,
    pub password: Option<String>,
    pub tls_mode: Option<TlsModeItem>,
}

impl From<spelaion_config::UrlConnection> for UrlFields {
    fn from(c: spelaion_config::UrlConnection) -> Self {
        Self {
            engine: c.engine.as_str().into(),
            host: c.host,
            port: c.port,
            database: c.database,
            user: c.user,
            password: c.password.map(|p| p.expose().to_string()),
            tls_mode: c.tls_mode.map(TlsModeItem::from),
        }
    }
}

/// What the "add connection" form sends. The password travels apart and is never stored in
/// the connection file.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionDraftItem {
    pub personal: bool,
    pub folder: String,
    pub name: String,
    /// Free text, over lines if needed; empty for none.
    pub description: String,
    /// As typed; the core normalises and validates them.
    pub tags: Vec<String>,
    /// An available engine id from the catalog (`postgres`, `sqlite`, `duckdb`…).
    pub engine: String,
    pub engine_kind: Option<String>,
    /// With `engine = "external"`: the engine of a plugin the user added (ADR-055).
    #[serde(default)]
    pub external_engine: Option<String>,
    pub env: String,
    pub host: String,
    pub port: Option<u16>,
    pub database: String,
    /// DuckDB: `database` is a folder of CSV, TSV and Parquet files (SDB-316).
    pub file_folder: bool,
    /// PostgreSQL behind a pooler (SDB-396); null for a direct connection.
    pub pooler: Option<PoolerItem>,
    /// MySQL and MariaDB: allow the cleartext password plugin (SDB-396). The core opens such a
    /// connection only over a checked certificate or an SSH tunnel.
    pub cleartext_password: bool,
    /// MySQL, MariaDB and SQL Server: the databases the connection shows (SDB-396); empty for
    /// all of them. PostgreSQL: the other databases it opens (ADR-074); empty for only its own.
    pub databases: Vec<String>,
    /// PostgreSQL: it opens every database the server lists (ADR-074).
    pub all_databases: bool,
    pub user: String,
    pub password_mode: PasswordMode,
    pub password_env: String,
    pub password_other: String,
    pub tls_mode: TlsModeItem,
    pub tls_ca: String,
    /// Client certificate and its private key (ADR-022); empty for none.
    pub tls_cert: String,
    pub tls_key: String,
    pub tunnel: String,
    /// Fixed local port of the SSH tunnel; null for a free one.
    pub local_port: Option<u16>,
    /// Through `kubectl port-forward` instead of a tunnel (ADR-015); `port` is the resource's.
    pub kubernetes: Option<KubernetesDraftItem>,
    /// SQLite on a server (with a tunnel): the program there; empty for `sqlite3`.
    pub sqlite3: String,
    pub read_only: bool,
    /// Seconds idle before a keep-alive (ADR-028); null or 0 for off.
    pub keepalive: Option<u32>,
    /// Seconds the database may take to connect (ADR-032); null for the default.
    pub connect_timeout: Option<u32>,
    /// Seconds a statement may run from the editor (ADR-035); `None` or 0 for no limit.
    pub statement_timeout: Option<u32>,
    pub mcp_exposed: bool,
    /// What agents may do: only read, write after approval, or read and write.
    pub mcp_writes: AgentWritesItem,
    /// Functions agents may call besides the engine's own (ADR-072, `[mcp] functions`), one
    /// entry per line as typed; the core trims, checks and saves them.
    pub mcp_functions: Vec<String>,
    /// SQL run on every new session (ADR-037); empty for none.
    pub session_setup: String,
    /// A setup statement the database rejects is skipped.
    pub ignore_setup_errors: bool,
    /// Where unqualified names are found when a session opens; empty for the server's.
    pub default_schema: String,
    /// `read-committed`…; null for the server's default.
    pub isolation: Option<String>,
    /// Column patterns this connection masks (ADR-051, `[masking] always`).
    pub mask_always: Vec<String>,
    /// Column patterns it leaves visible (`[masking] never`).
    pub mask_never: Vec<String>,
}

impl TryFrom<ConnectionDraftItem> for spelaion_config::ConnectionDraft {
    type Error = String;

    fn try_from(item: ConnectionDraftItem) -> Result<Self, String> {
        use spelaion_config::{PasswordChoice, Source, TlsModeConfig};
        let engine = engine_named(&item.engine)?;
        Ok(Self {
            source: if item.personal {
                Source::User
            } else {
                Source::Workspace
            },
            folder: item.folder,
            name: item.name,
            description: item.description,
            tags: item.tags,
            engine,
            engine_kind: item.engine_kind,
            external_engine: item.external_engine,
            env: item.env,
            host: item.host,
            port: item.port,
            database: item.database,
            file_folder: item.file_folder,
            pooler: item.pooler.map(Into::into),
            cleartext_password: item.cleartext_password,
            databases: item.databases,
            all_databases: item.all_databases,
            user: item.user,
            password: match item.password_mode {
                PasswordMode::None => PasswordChoice::None,
                PasswordMode::Keychain => PasswordChoice::Keychain,
                PasswordMode::Prompt => PasswordChoice::Prompt,
                PasswordMode::Env => PasswordChoice::Env(item.password_env),
                PasswordMode::Other => PasswordChoice::Other(item.password_other),
                mode @ (PasswordMode::AwsRds
                | PasswordMode::AzureAd
                | PasswordMode::GoogleCloudSql) => {
                    PasswordChoice::CloudToken(mode.cloud_token().expect("a cloud token mode"))
                }
            },
            tls_mode: match item.tls_mode {
                TlsModeItem::Disable => TlsModeConfig::Disable,
                TlsModeItem::Prefer => TlsModeConfig::Prefer,
                TlsModeItem::Require => TlsModeConfig::Require,
                TlsModeItem::VerifyCa => TlsModeConfig::VerifyCa,
                TlsModeItem::VerifyFull => TlsModeConfig::VerifyFull,
            },
            tls_ca: item.tls_ca,
            tls_cert: item.tls_cert,
            tls_key: item.tls_key,
            tunnel: item.tunnel,
            local_port: item.local_port,
            kubernetes: item.kubernetes.map(Into::into),
            sqlite3: item.sqlite3,
            read_only: item.read_only,
            keepalive: item.keepalive,
            connect_timeout: item.connect_timeout,
            statement_timeout: item.statement_timeout,
            mcp_exposed: item.mcp_exposed,
            mcp_writes: item.mcp_writes.into(),
            mcp_functions: item.mcp_functions,
            session: spelaion_config::SessionDraft {
                setup: item.session_setup,
                ignore_setup_errors: item.ignore_setup_errors,
                schema: item.default_schema,
                isolation: match item.isolation.as_deref() {
                    None | Some("") => None,
                    Some(text) => Some(
                        spelaion_config::IsolationLevel::parse(text)
                            .ok_or_else(|| format!("unknown isolation level: {text}"))?,
                    ),
                },
            },
            masking: spelaion_config::MaskingConfig {
                always: item.mask_always,
                never: item.mask_never,
            },
        })
    }
}

impl From<spelaion_config::ConnectionDraft> for ConnectionDraftItem {
    fn from(draft: spelaion_config::ConnectionDraft) -> Self {
        use spelaion_config::{PasswordChoice, Source};
        let (password_mode, password_env, password_other) = match draft.password {
            PasswordChoice::None => (PasswordMode::None, String::new(), String::new()),
            PasswordChoice::Keychain => (PasswordMode::Keychain, String::new(), String::new()),
            PasswordChoice::Prompt => (PasswordMode::Prompt, String::new(), String::new()),
            PasswordChoice::Env(var) => (PasswordMode::Env, var, String::new()),
            PasswordChoice::Other(reference) => (PasswordMode::Other, String::new(), reference),
            PasswordChoice::CloudToken(token) => (
                PasswordMode::from_cloud_token(token),
                String::new(),
                String::new(),
            ),
        };
        Self {
            personal: match draft.source {
                Source::User => true,
                Source::Workspace => false,
            },
            folder: draft.folder,
            name: draft.name,
            description: draft.description,
            tags: draft.tags,
            engine: draft.engine.as_str().into(),
            engine_kind: draft.engine_kind,
            external_engine: draft.external_engine,
            env: draft.env,
            host: draft.host,
            port: draft.port,
            database: draft.database,
            file_folder: draft.file_folder,
            pooler: draft.pooler.map(Into::into),
            cleartext_password: draft.cleartext_password,
            databases: draft.databases,
            all_databases: draft.all_databases,
            user: draft.user,
            password_mode,
            password_env,
            password_other,
            tls_mode: draft.tls_mode.into(),
            tls_ca: draft.tls_ca,
            tls_cert: draft.tls_cert,
            tls_key: draft.tls_key,
            tunnel: draft.tunnel,
            local_port: draft.local_port,
            kubernetes: draft.kubernetes.map(Into::into),
            sqlite3: draft.sqlite3,
            read_only: draft.read_only,
            keepalive: draft.keepalive,
            connect_timeout: draft.connect_timeout,
            statement_timeout: draft.statement_timeout,
            mcp_exposed: draft.mcp_exposed,
            mcp_writes: draft.mcp_writes.into(),
            mcp_functions: draft.mcp_functions,
            session_setup: draft.session.setup,
            ignore_setup_errors: draft.session.ignore_setup_errors,
            default_schema: draft.session.schema,
            isolation: draft
                .session
                .isolation
                .map(|level| level.as_str().to_string()),
            mask_always: draft.masking.always,
            mask_never: draft.masking.never,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum SshAuthItem {
    Agent,
    Key,
    Password,
    KeyboardInteractive,
}

/// One hop of the tunnel editor. The password travels apart and never reaches the file.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HopDraftItem {
    pub host: String,
    pub port: Option<u16>,
    pub user: String,
    /// Methods to try, in order.
    pub auth: Vec<SshAuthItem>,
    pub identity_file: String,
    pub password_mode: PasswordMode,
    pub password_env: String,
    pub password_other: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TunnelDraftItem {
    pub personal: bool,
    pub name: String,
    pub hops: Vec<HopDraftItem>,
    /// Seconds; null for the default (15), 0 for none.
    pub keepalive_interval: Option<u32>,
    /// Null for the default (3), 0 never gives up.
    pub keepalive_count: Option<u32>,
    /// Seconds; null for the default (15).
    pub connect_timeout: Option<u32>,
    /// A SOCKS5 or HTTP proxy in front of the first hop, or instead of hops (ADR-027).
    pub proxy: Option<ProxyDraftItem>,
    /// AWS SSM in front of the first hop, or instead of hops (ADR-050).
    pub ssm: Option<SsmDraftItem>,
    /// A Kubernetes profile (ADR-050): then no hops, proxy or SSH settings are saved.
    pub kubernetes: Option<KubernetesDraftItem>,
    /// A program run before the route opens, with any route or alone (ADR-076).
    pub before: Option<BeforeDraftItem>,
}

/// The program a network profile runs before its route opens (ADR-076). It holds no secret.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BeforeDraftItem {
    pub program: String,
    /// Each its own argument.
    pub args: Vec<String>,
    /// Seconds; null for the default (30).
    pub timeout: Option<u32>,
}

/// The AWS SSM section of the network profile editor (ADR-050); empty fields mean the AWS
/// CLI's defaults. It holds no secret.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SsmDraftItem {
    pub target: String,
    pub region: String,
    pub profile: String,
    pub aws: String,
}

/// A connection opened in the editor.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct EditedConnectionItem {
    pub draft: ConnectionDraftItem,
    /// The file's revision, for a save to refuse a file changed on disk.
    pub revision: String,
    /// Whether the system keychain holds this connection's password (never its value): the
    /// form offers to keep a saved password only then.
    pub password_stored: bool,
}

/// A tunnel opened in the editor.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct EditedTunnelItem {
    pub draft: TunnelDraftItem,
    pub revision: String,
    /// Whether the system keychain holds each hop's password, in order (never the values).
    pub hop_passwords_stored: Vec<bool>,
    /// Whether it holds the proxy's password.
    pub proxy_password_stored: bool,
}

/// A proxy's protocol; `socks4` (SOCKS4a for a host name) has a user id and no password.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ProxyTypeItem {
    Socks5,
    Socks4,
    Http,
}

/// The proxy section of the tunnel editor. Its password, if typed, travels apart.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProxyDraftItem {
    pub kind: ProxyTypeItem,
    pub host: String,
    pub port: Option<u16>,
    pub user: String,
    pub password_mode: PasswordMode,
    pub password_env: String,
    pub password_other: String,
}

/// The Kubernetes tab of the connection form; empty fields mean the defaults.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct KubernetesDraftItem {
    pub context: String,
    pub namespace: String,
    pub resource: String,
    pub kubeconfig: String,
    pub kubectl: String,
}

impl From<KubernetesDraftItem> for spelaion_config::KubernetesDraft {
    fn from(k: KubernetesDraftItem) -> Self {
        Self {
            context: k.context,
            namespace: k.namespace,
            resource: k.resource,
            kubeconfig: k.kubeconfig,
            kubectl: k.kubectl,
        }
    }
}

/// Which editor asks `kubectl` for its lists, so its values are checked against trust before
/// a process starts (ADR-015, ADR-050).
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum KubeEditor {
    /// The connection form's Kubernetes tab; `editing` is the connection's identity, and
    /// `profile` the Kubernetes network profile it uses, whose settings come first. `repository`
    /// is the open folder a new one is saved into (its root; `None`: the shown folder, ADR-075).
    Connection {
        personal: bool,
        editing: Option<ConnectionKeyItem>,
        repository: Option<String>,
        profile: Option<String>,
    },
    /// The network profile editor; `editing` is the profile's name, and `repository` the open
    /// folder whose profile it edits (its root; `None`: the shown folder, ADR-075).
    Profile {
        personal: bool,
        editing: Option<String>,
        repository: Option<String>,
    },
}

/// A port of a Kubernetes resource, for the port picker.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct KubePortItem {
    pub port: u16,
    pub name: Option<String>,
    pub container: Option<String>,
}

impl From<spelaion_core::kube::ResourcePort> for KubePortItem {
    fn from(p: spelaion_core::kube::ResourcePort) -> Self {
        Self {
            port: p.port,
            name: p.name,
            container: p.container,
        }
    }
}

impl From<spelaion_config::KubernetesDraft> for KubernetesDraftItem {
    fn from(k: spelaion_config::KubernetesDraft) -> Self {
        Self {
            context: k.context,
            namespace: k.namespace,
            resource: k.resource,
            kubeconfig: k.kubeconfig,
            kubectl: k.kubectl,
        }
    }
}

/// The personal range of local ports for SSH tunnels, both ends included.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TunnelPortsItem {
    pub min: u16,
    pub max: u16,
}

/// A tunnel file shown as a network profile (ADR-027), for Settings → Network. Only what the
/// file says: nothing is resolved, so a repository's profiles can be listed before trusting it.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct NetworkProfileItem {
    pub name: String,
    pub personal: bool,
    /// The open folder a repository profile belongs to (its root, as `OpenFolderItem::root`
    /// names it), whose editor commands it is edited with (ADR-075); `None` for a personal one.
    pub repository: Option<String>,
    /// `socks5 host:port`, `socks4 host:port` or `http host:port`.
    pub proxy: Option<String>,
    /// `user@host:port` per hop, in order.
    pub hops: Vec<String>,
    /// AWS SSM (ADR-050): `target (region, profile)`, before the hops.
    pub ssm: Option<String>,
    /// A Kubernetes profile (ADR-050): `context / namespace / resource`, with `…` where the
    /// profile leaves it out.
    pub kubernetes: Option<String>,
    /// The program it runs before its route opens, or alone (ADR-076), as the file writes it.
    pub before: Option<String>,
    /// Display names of the connections that use it.
    pub used_by: Vec<String>,
}

impl NetworkProfileItem {
    pub fn of(config: &spelaion_config::Config, entry: &spelaion_config::TunnelEntry) -> Self {
        Self {
            name: entry.name.clone(),
            personal: entry.source == spelaion_config::Source::User,
            repository: profile_repository(config, entry),
            proxy: entry.file.proxy.as_ref().map(|proxy| {
                let kind = match proxy.kind {
                    spelaion_config::ProxyType::Socks5 => "socks5",
                    spelaion_config::ProxyType::Socks4 => "socks4",
                    spelaion_config::ProxyType::Http => "http",
                };
                format!("{kind} {}:{}", proxy.host, proxy.port)
            }),
            hops: entry
                .file
                .hops
                .iter()
                .map(|hop| format!("{}@{}:{}", hop.user, hop.host, hop.port.unwrap_or(22)))
                .collect(),
            ssm: entry.file.ssm.as_ref().map(|ssm| {
                let details: Vec<&str> = [ssm.region.as_deref(), ssm.profile.as_deref()]
                    .into_iter()
                    .flatten()
                    .collect();
                if details.is_empty() {
                    ssm.target.clone()
                } else {
                    format!("{} ({})", ssm.target, details.join(", "))
                }
            }),
            kubernetes: entry.file.kubernetes.as_ref().map(|k| {
                let part = |v: &Option<String>| v.clone().unwrap_or_else(|| "…".into());
                format!(
                    "{} / {} / {}",
                    part(&k.context),
                    part(&k.namespace),
                    part(&k.resource)
                )
            }),
            before: entry.file.before.as_ref().map(|b| b.program.clone()),
            used_by: spelaion_config::tunnel_users(config, entry.source, &entry.name),
        }
    }
}

/// Result of testing a network profile from its editor (ADR-032).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TunnelTestOutcome {
    Tested {
        report: TestReportItem,
    },
    /// The repository is not trusted: ask before resolving anything.
    Untrusted,
}

impl From<SshAuthItem> for spelaion_config::SshAuth {
    fn from(item: SshAuthItem) -> Self {
        match item {
            SshAuthItem::Agent => Self::Agent,
            SshAuthItem::Key => Self::Key,
            SshAuthItem::Password => Self::Password,
            SshAuthItem::KeyboardInteractive => Self::KeyboardInteractive,
        }
    }
}

impl From<spelaion_config::SshAuth> for SshAuthItem {
    fn from(auth: spelaion_config::SshAuth) -> Self {
        match auth {
            spelaion_config::SshAuth::Agent => Self::Agent,
            spelaion_config::SshAuth::Key => Self::Key,
            spelaion_config::SshAuth::Password => Self::Password,
            spelaion_config::SshAuth::KeyboardInteractive => Self::KeyboardInteractive,
        }
    }
}

fn password_choice(
    mode: PasswordMode,
    env: String,
    other: String,
) -> spelaion_config::PasswordChoice {
    use spelaion_config::PasswordChoice;
    match mode {
        PasswordMode::None => PasswordChoice::None,
        PasswordMode::Keychain => PasswordChoice::Keychain,
        PasswordMode::Prompt => PasswordChoice::Prompt,
        PasswordMode::Env => PasswordChoice::Env(env),
        PasswordMode::Other => PasswordChoice::Other(other),
        // Not offered for SSH hops: the core refuses it with a message.
        mode @ (PasswordMode::AwsRds | PasswordMode::AzureAd | PasswordMode::GoogleCloudSql) => {
            PasswordChoice::CloudToken(mode.cloud_token().expect("a cloud token mode"))
        }
    }
}

fn password_fields(choice: spelaion_config::PasswordChoice) -> (PasswordMode, String, String) {
    use spelaion_config::PasswordChoice;
    match choice {
        PasswordChoice::None => (PasswordMode::None, String::new(), String::new()),
        PasswordChoice::Keychain => (PasswordMode::Keychain, String::new(), String::new()),
        PasswordChoice::Prompt => (PasswordMode::Prompt, String::new(), String::new()),
        PasswordChoice::Env(var) => (PasswordMode::Env, var, String::new()),
        PasswordChoice::Other(reference) => (PasswordMode::Other, String::new(), reference),
        PasswordChoice::CloudToken(token) => (
            PasswordMode::from_cloud_token(token),
            String::new(),
            String::new(),
        ),
    }
}

impl From<TunnelDraftItem> for spelaion_config::TunnelDraft {
    fn from(item: TunnelDraftItem) -> Self {
        use spelaion_config::{HopDraft, Source};
        Self {
            source: if item.personal {
                Source::User
            } else {
                Source::Workspace
            },
            name: item.name,
            hops: item
                .hops
                .into_iter()
                .map(|hop| HopDraft {
                    host: hop.host,
                    port: hop.port,
                    user: hop.user,
                    auth: hop.auth.into_iter().map(Into::into).collect(),
                    identity_file: hop.identity_file,
                    password: password_choice(
                        hop.password_mode,
                        hop.password_env,
                        hop.password_other,
                    ),
                })
                .collect(),
            options: spelaion_config::TunnelDraftOptions {
                keepalive_interval: item.keepalive_interval,
                keepalive_count: item.keepalive_count,
                connect_timeout: item.connect_timeout,
            },
            proxy: item.proxy.map(|proxy| spelaion_config::ProxyDraft {
                kind: match proxy.kind {
                    ProxyTypeItem::Socks5 => spelaion_config::ProxyType::Socks5,
                    ProxyTypeItem::Socks4 => spelaion_config::ProxyType::Socks4,
                    ProxyTypeItem::Http => spelaion_config::ProxyType::Http,
                },
                host: proxy.host,
                port: proxy.port,
                user: proxy.user,
                password: password_choice(
                    proxy.password_mode,
                    proxy.password_env,
                    proxy.password_other,
                ),
            }),
            ssm: item.ssm.map(|ssm| spelaion_config::SsmDraft {
                target: ssm.target,
                region: ssm.region,
                profile: ssm.profile,
                aws: ssm.aws,
            }),
            kubernetes: item
                .kubernetes
                .map(|k| spelaion_config::KubernetesProfileDraft {
                    context: k.context,
                    namespace: k.namespace,
                    resource: k.resource,
                    kubeconfig: k.kubeconfig,
                    kubectl: k.kubectl,
                }),
            before: item.before.map(|before| spelaion_config::BeforeDraft {
                program: before.program,
                args: before.args,
                timeout: before.timeout,
            }),
        }
    }
}

impl From<spelaion_config::TunnelDraft> for TunnelDraftItem {
    fn from(draft: spelaion_config::TunnelDraft) -> Self {
        Self {
            personal: match draft.source {
                spelaion_config::Source::User => true,
                spelaion_config::Source::Workspace => false,
            },
            name: draft.name,
            hops: draft
                .hops
                .into_iter()
                .map(|hop| {
                    let (password_mode, password_env, password_other) =
                        password_fields(hop.password);
                    HopDraftItem {
                        host: hop.host,
                        port: hop.port,
                        user: hop.user,
                        auth: hop.auth.into_iter().map(Into::into).collect(),
                        identity_file: hop.identity_file,
                        password_mode,
                        password_env,
                        password_other,
                    }
                })
                .collect(),
            keepalive_interval: draft.options.keepalive_interval,
            keepalive_count: draft.options.keepalive_count,
            connect_timeout: draft.options.connect_timeout,
            proxy: draft.proxy.map(|proxy| {
                let (password_mode, password_env, password_other) = password_fields(proxy.password);
                ProxyDraftItem {
                    kind: match proxy.kind {
                        spelaion_config::ProxyType::Socks5 => ProxyTypeItem::Socks5,
                        spelaion_config::ProxyType::Socks4 => ProxyTypeItem::Socks4,
                        spelaion_config::ProxyType::Http => ProxyTypeItem::Http,
                    },
                    host: proxy.host,
                    port: proxy.port,
                    user: proxy.user,
                    password_mode,
                    password_env,
                    password_other,
                }
            }),
            ssm: draft.ssm.map(|ssm| SsmDraftItem {
                target: ssm.target,
                region: ssm.region,
                profile: ssm.profile,
                aws: ssm.aws,
            }),
            kubernetes: draft.kubernetes.map(|k| KubernetesDraftItem {
                context: k.context,
                namespace: k.namespace,
                resource: k.resource,
                kubeconfig: k.kubeconfig,
                kubectl: k.kubectl,
            }),
            before: draft.before.map(|before| BeforeDraftItem {
                program: before.program,
                args: before.args,
                timeout: before.timeout,
            }),
        }
    }
}

/// Text format to copy or export rows in.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum TextFormat {
    Tsv,
    Csv,
    Json,
    SqlInsert,
    Markdown,
    InList,
    Html,
    /// Files only (SDB-391).
    Ndjson,
    Parquet,
    ArrowIpc,
    /// Files only (SDB-390).
    Xlsx,
}

/// How column names are copied (see `spelaion_core::NameStyle`).
#[derive(Debug, Clone, Copy, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum NameStyleItem {
    Plain,
    Quoted,
    Qualified,
    List,
}

impl From<NameStyleItem> for spelaion_core::NameStyle {
    fn from(item: NameStyleItem) -> Self {
        match item {
            NameStyleItem::Plain => Self::Plain,
            NameStyleItem::Quoted => Self::Quoted,
            NameStyleItem::Qualified => Self::Qualified,
            NameStyleItem::List => Self::List,
        }
    }
}

/// What a search in a result found (`None` from `find_in_result` when a newer search on the
/// same result replaced it).
#[derive(Debug, Clone, Copy, Serialize, Type)]
pub struct FindOutcome {
    pub count: u32,
    /// More matches than the core keeps: the count reads "N+".
    pub truncated: bool,
}

/// A cell that matches the search: its row in the current view and its column.
#[derive(Debug, Clone, Copy, Serialize, Type)]
pub struct FindMatchItem {
    pub row: u32,
    pub column: u32,
}

/// The match stepped to, and its place among all of them (from 0).
#[derive(Debug, Clone, Copy, Serialize, Type)]
pub struct FindStepItem {
    pub index: u32,
    pub row: u32,
    pub column: u32,
}

/// The engine behind the id the UI uses (`postgres`, `mysql`…).
pub fn engine_named(name: &str) -> Result<spelaion_config::Engine, String> {
    spelaion_config::Engine::parse(name).ok_or_else(|| format!("unsupported engine: {name}"))
}

#[cfg(test)]
mod tests {
    use super::engine_named;

    /// Every engine the "add connection" picker offers comes back from the id the form sends:
    /// one missing here fails the form's test, save and engine change.
    #[test]
    fn every_engine_of_the_picker_is_named_by_its_id() {
        for engine in spelaion_core::engine_catalog()
            .into_iter()
            .filter_map(|info| info.engine)
        {
            assert_eq!(engine_named(engine.as_str()), Ok(engine));
        }
    }

    /// Every engine of the configuration, picker or not, is named by its text, so a new
    /// engine cannot be missing from the form's names (`Engine::ALL` is checked to be complete
    /// in `spelaion-config`'s `tests/engine_names.rs`).
    #[test]
    fn every_engine_is_named_by_its_text() {
        for engine in spelaion_config::Engine::ALL {
            assert_eq!(engine_named(engine.as_str()), Ok(engine));
        }
        assert!(engine_named("snowflake").is_err());
    }

    /// What the store keeps under a folder names that folder's connection; a personal one has
    /// no folder wherever it was kept; nothing names no connection (ADR-075, SDB-502).
    #[test]
    fn a_stored_connection_names_its_own_folder() {
        use super::ConnectionKeyItem;
        let shop = ConnectionKeyItem::stored("/work/shop", "prod/orders").expect("named");
        assert_eq!(shop.folder.as_deref(), Some("/work/shop"));
        assert_eq!(shop.id, "prod/orders");
        let personal = ConnectionKeyItem::stored("/work/shop", "~/local").expect("named");
        assert_eq!(personal.folder, None);
        assert_eq!(
            ConnectionKeyItem::stored("", "~/local")
                .expect("named")
                .folder,
            None
        );
        assert!(ConnectionKeyItem::stored("/work/shop", "").is_none());
        // A repository connection kept outside any folder cannot be told apart from another's.
        assert!(ConnectionKeyItem::stored("", "prod/orders").is_none());
    }

    /// Every kind of object the UI names comes back as itself: `browse_statement` reads it.
    #[test]
    fn every_kind_of_object_is_named_back() {
        for kind in super::OBJECT_KINDS {
            assert_eq!(
                super::object_kind_named(super::object_kind_name(kind)),
                Some(kind)
            );
        }
        assert_eq!(super::object_kind_named("nosuch"), None);
    }

    /// A Cassandra table opens with its bounded statement (it once came back as nothing, so the
    /// explorer's double-click did nothing).
    #[test]
    fn a_cassandra_table_is_browsed_with_its_bounded_statement() {
        let dialect = spelaion_core::dialect_of(spelaion_config::Engine::Cassandra).expect("CQL");
        let object = spelaion_driver_api::ObjectInfo {
            schema: "shop".into(),
            name: "Orders".into(),
            kind: super::object_kind_named("table").expect("a table"),
            estimated_rows: None,
            comment: None,
        };
        assert_eq!(
            dialect.browse_statement(&object).as_deref(),
            Some("SELECT * FROM shop.\"Orders\" LIMIT 200")
        );
        // An engine queried with SQL browses nothing this way: its tables open in a table data
        // tab.
        let postgres = spelaion_core::dialect_of(spelaion_config::Engine::Postgres).expect("SQL");
        assert_eq!(postgres.browse_statement(&object), None);
    }

    /// Every bookmark kind the page sends is the store's own word for it, and a word the
    /// store does not know is refused, never taken for another kind (SDB-376).
    #[test]
    fn every_bookmark_kind_is_the_store_s_and_an_unknown_one_is_refused() {
        use super::BookmarkKindItem;
        for kind in spelaion_core::BookmarkKind::ALL {
            let item: BookmarkKindItem = serde_json::from_str(&format!("\"{}\"", kind.as_str()))
                .unwrap_or_else(|e| panic!("{}: {e}", kind.as_str()));
            assert_eq!(spelaion_core::BookmarkKind::from(item), kind);
            assert_eq!(BookmarkKindItem::from(kind), item);
        }
        for unknown in ["dictionary", "Table", ""] {
            assert!(
                serde_json::from_str::<BookmarkKindItem>(&format!("\"{unknown}\"")).is_err(),
                "{unknown:?}"
            );
        }
    }

    /// A record whose decision this build does not know stays unknown on the page.
    #[test]
    fn an_unknown_audit_decision_is_shown_as_unknown() {
        use super::AuditStatusItem;
        assert_eq!(
            AuditStatusItem::from(spelaion_core::AuditDecision::Unknown),
            AuditStatusItem::Unknown
        );
    }
}

/// What changing a connection's engine does to its settings (ADR-030), by the file's field
/// names. Values are what the form shows: a password only as its reference.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct EngineChangeItem {
    pub from: String,
    pub to: String,
    pub kept: Vec<String>,
    pub changed: Vec<FieldChangeItem>,
    pub dropped: Vec<String>,
    pub required: Vec<String>,
}

impl From<spelaion_config::EngineChange> for EngineChangeItem {
    fn from(change: spelaion_config::EngineChange) -> Self {
        Self {
            from: change.from.as_str().into(),
            to: change.to.as_str().into(),
            kept: change.kept,
            changed: change
                .changed
                .into_iter()
                .map(|f| FieldChangeItem {
                    field: f.field,
                    before: f.before,
                    after: f.after,
                })
                .collect(),
            dropped: change.dropped,
            required: change.required,
        }
    }
}

/// The form of a connection mapped to another engine, and what that did.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MappedConnectionItem {
    pub draft: ConnectionDraftItem,
    pub change: EngineChangeItem,
}

/// A connection made by "Duplicate" (ADR-030).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DuplicatedItem {
    pub id: String,
    pub name: String,
    /// Its password was in the keychain and the copy has its own entry now.
    pub password_copied: bool,
}

/// The clipboard form of a connection: no secrets, nothing that runs a program.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardConnectionItem {
    pub text: String,
    /// Settings left out of the text, by the file's field names.
    pub left_out: Vec<String>,
}

/// A personal connection made from clipboard text (ADR-030).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PastedItem {
    pub id: String,
    pub name: String,
    /// Settings of the text that were not taken, by the file's field names.
    pub left_out: Vec<String>,
}

/// A connection name pattern checked and shown for two sample connections.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct NamePatternPreview {
    /// For a PostgreSQL server; empty when the pattern is not valid.
    pub server: String,
    /// For a SQLite file.
    pub file: String,
    /// Why the pattern is not valid.
    pub error: Option<String>,
    /// Unknown variables, each shown to the user.
    pub unknown: Vec<String>,
    /// Every variable a pattern can use.
    pub variables: Vec<String>,
}

/// Why a statement asks for confirmation before running (see `spelaion_core::Risk`).
#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum RiskKind {
    DeleteAll,
    UpdateAll,
    Drop,
    Truncate,
    UncheckedWrite,
    DataChange,
    Execution,
    /// The engine is read as standard SQL and the statement holds text its server may read
    /// otherwise (ADR-079, point 6).
    OtherReading,
    /// The engine's versions end the statement's comments in different places, and one of them
    /// runs something riskier than what is read here (ADR-118).
    OtherCommentEnd,
}

impl From<spelaion_core::Risk> for RiskKind {
    fn from(risk: spelaion_core::Risk) -> Self {
        use spelaion_core::Risk;
        match risk {
            Risk::DeleteAll => Self::DeleteAll,
            Risk::UpdateAll => Self::UpdateAll,
            Risk::Drop => Self::Drop,
            Risk::Truncate => Self::Truncate,
            Risk::UncheckedWrite => Self::UncheckedWrite,
            Risk::DataChange => Self::DataChange,
            Risk::Execution => Self::Execution,
            Risk::OtherReading => Self::OtherReading,
            Risk::OtherCommentEnd => Self::OtherCommentEnd,
        }
    }
}

/// A statement of a script that needs confirmation; `start`/`end` in UTF-8 bytes.
#[derive(Debug, Clone, Copy, Serialize, Type)]
pub struct RiskyItem {
    pub index: u32,
    pub start: u32,
    pub end: u32,
    pub risk: RiskKind,
}

impl From<spelaion_core::RiskyStatement> for RiskyItem {
    fn from(r: spelaion_core::RiskyStatement) -> Self {
        let n = |v: usize| u32::try_from(v).unwrap_or(u32::MAX);
        Self {
            index: n(r.index),
            start: n(r.span.start),
            end: n(r.span.end),
            risk: r.risk.into(),
        }
    }
}

/// SQL the explorer can write for a table (see `spelaion_core::SqlTemplate`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum SqlTemplateItem {
    Preview,
    Select,
    SelectByKey,
    SelectIn,
    Insert,
    Upsert,
    Merge,
    Update,
    UpdateFrom,
    Delete,
    DeleteUsing,
}

impl From<SqlTemplateItem> for spelaion_core::SqlTemplate {
    fn from(item: SqlTemplateItem) -> Self {
        match item {
            SqlTemplateItem::Preview => Self::Preview,
            SqlTemplateItem::Select => Self::Select,
            SqlTemplateItem::SelectByKey => Self::SelectByKey,
            SqlTemplateItem::SelectIn => Self::SelectIn,
            SqlTemplateItem::Insert => Self::Insert,
            SqlTemplateItem::Upsert => Self::Upsert,
            SqlTemplateItem::Merge => Self::Merge,
            SqlTemplateItem::UpdateFrom => Self::UpdateFrom,
            SqlTemplateItem::DeleteUsing => Self::DeleteUsing,
            SqlTemplateItem::Update => Self::Update,
            SqlTemplateItem::Delete => Self::Delete,
        }
    }
}

impl From<spelaion_core::SqlTemplate> for SqlTemplateItem {
    fn from(template: spelaion_core::SqlTemplate) -> Self {
        use spelaion_core::SqlTemplate;
        match template {
            SqlTemplate::Preview => Self::Preview,
            SqlTemplate::Select => Self::Select,
            SqlTemplate::SelectByKey => Self::SelectByKey,
            SqlTemplate::SelectIn => Self::SelectIn,
            SqlTemplate::Insert => Self::Insert,
            SqlTemplate::Upsert => Self::Upsert,
            SqlTemplate::Merge => Self::Merge,
            SqlTemplate::UpdateFrom => Self::UpdateFrom,
            SqlTemplate::DeleteUsing => Self::DeleteUsing,
            SqlTemplate::Update => Self::Update,
            SqlTemplate::Delete => Self::Delete,
        }
    }
}

/// A column filter operator (see `spelaion_core::FilterOp`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum FilterOpItem {
    Eq,
    NotEq,
    Gt,
    Lt,
    Ge,
    Le,
    Like,
    NotLike,
    Contains,
    NotContains,
    IsNull,
    IsNotNull,
}

impl From<FilterOpItem> for spelaion_core::FilterOp {
    fn from(item: FilterOpItem) -> Self {
        match item {
            FilterOpItem::Eq => Self::Eq,
            FilterOpItem::NotEq => Self::NotEq,
            FilterOpItem::Gt => Self::Gt,
            FilterOpItem::Lt => Self::Lt,
            FilterOpItem::Ge => Self::Ge,
            FilterOpItem::Le => Self::Le,
            FilterOpItem::Like => Self::Like,
            FilterOpItem::NotLike => Self::NotLike,
            FilterOpItem::Contains => Self::Contains,
            FilterOpItem::NotContains => Self::NotContains,
            FilterOpItem::IsNull => Self::IsNull,
            FilterOpItem::IsNotNull => Self::IsNotNull,
        }
    }
}

/// One condition on a result column; all of them must hold.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ColumnFilterItem {
    pub column: u32,
    pub op: FilterOpItem,
    pub value: String,
}

impl From<ColumnFilterItem> for spelaion_core::ColumnFilter {
    fn from(item: ColumnFilterItem) -> Self {
        Self {
            column: item.column as usize,
            op: item.op.into(),
            value: item.value,
        }
    }
}

impl From<spelaion_core::FilterOp> for FilterOpItem {
    fn from(op: spelaion_core::FilterOp) -> Self {
        use spelaion_core::FilterOp;
        match op {
            FilterOp::Eq => Self::Eq,
            FilterOp::NotEq => Self::NotEq,
            FilterOp::Gt => Self::Gt,
            FilterOp::Lt => Self::Lt,
            FilterOp::Ge => Self::Ge,
            FilterOp::Le => Self::Le,
            FilterOp::Like => Self::Like,
            FilterOp::NotLike => Self::NotLike,
            FilterOp::Contains => Self::Contains,
            FilterOp::NotContains => Self::NotContains,
            FilterOp::IsNull => Self::IsNull,
            FilterOp::IsNotNull => Self::IsNotNull,
        }
    }
}

/// A condition the core wrote (filtering to a group), as the page keeps the filters in force.
impl From<spelaion_core::ColumnFilter> for ColumnFilterItem {
    fn from(filter: spelaion_core::ColumnFilter) -> Self {
        Self {
            column: u32::try_from(filter.column).unwrap_or(u32::MAX),
            op: filter.op.into(),
            value: filter.value,
        }
    }
}

/// One key of a result's sort: a result column by position, and its direction.
#[derive(Debug, Clone, Deserialize, Serialize, Type)]
pub struct SortKeyItem {
    pub column: u32,
    pub descending: bool,
}

impl From<SortKeyItem> for spelaion_core::SortKey {
    fn from(item: SortKeyItem) -> Self {
        Self {
            column: item.column as usize,
            descending: item.descending,
        }
    }
}

/// The keys of a sort as the core takes them.
pub fn sort_keys(items: Vec<SortKeyItem>) -> Vec<spelaion_core::SortKey> {
    items.into_iter().map(Into::into).collect()
}

/// One key of a table data tab's sort: a column of the table by name, and its direction.
#[derive(Debug, Clone, Deserialize, Type)]
pub struct ColumnSortItem {
    pub column: String,
    pub descending: bool,
}

impl From<ColumnSortItem> for spelaion_core::ColumnSort {
    fn from(item: ColumnSortItem) -> Self {
        Self {
            column: item.column,
            descending: item.descending,
        }
    }
}

/// How a result's column conditions are read together: all of them or any, telling upper
/// case from lower case in text or not.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FilterModeItem {
    pub any: bool,
    pub match_case: bool,
}

impl From<spelaion_core::FilterMode> for FilterModeItem {
    fn from(mode: spelaion_core::FilterMode) -> Self {
        Self {
            any: mode.any,
            match_case: mode.match_case,
        }
    }
}

impl From<FilterModeItem> for spelaion_core::FilterMode {
    fn from(item: FilterModeItem) -> Self {
        Self {
            any: item.any,
            match_case: item.match_case,
        }
    }
}

/// A stored default filter the core refused when the tab opened.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RefusedFilterItem {
    pub filter: String,
    pub reason: String,
}

/// What a table data tab remembers of its table's filters, every one checked by the core as
/// it was read: the history newest first, and the default the tab opens with.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TableFiltersItem {
    pub history: Vec<String>,
    pub default: Option<String>,
    /// The stored default did not pass the check: the tab opens without it and says so.
    pub refused_default: Option<RefusedFilterItem>,
}

impl From<spelaion_core::TableFilters> for TableFiltersItem {
    fn from(filters: spelaion_core::TableFilters) -> Self {
        Self {
            history: filters.history,
            default: filters.default,
            refused_default: filters.refused_default.map(|refused| RefusedFilterItem {
                filter: refused.filter,
                reason: refused.reason,
            }),
        }
    }
}

/// One of a column's most frequent values, offered as a filter's value.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PickableValueItem {
    /// `None` for NULL.
    pub value: Option<String>,
    pub count: f64,
}

/// A column's most frequent values to pick a filter's value from. A masked column's are
/// never read (ADR-051).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TopValuesOutcome {
    Done {
        values: Vec<PickableValueItem>,
        /// Counted over the first `sample_rows` rows only.
        sampled: bool,
        sample_rows: f64,
    },
    Cancelled,
    Masked,
}

/// A page of a table for the table data tab (see `spelaion_core::TablePage`).
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TablePageItem {
    pub schema: String,
    pub name: String,
    pub filter: String,
    pub order_by: String,
    pub limit: u32,
    pub offset: u32,
}

impl From<TablePageItem> for spelaion_core::TablePage {
    fn from(item: TablePageItem) -> Self {
        Self {
            schema: item.schema,
            name: item.name,
            filter: item.filter,
            order_by: item.order_by,
            limit: item.limit.into(),
            offset: item.offset.into(),
        }
    }
}

/// A value typed in the grid for a result column (`None` is NULL).
#[derive(Debug, Clone, Deserialize, Type)]
pub struct CellEditItem {
    pub column: u32,
    pub value: Option<String>,
}

/// A value given to a cell: text, NULL or the column's default (ADR-044).
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CellInputItem {
    Text { text: String },
    Null,
    Default,
}

impl From<CellInputItem> for spelaion_core::CellInput {
    fn from(item: CellInputItem) -> Self {
        match item {
            CellInputItem::Text { text } => Self::Text(text),
            CellInputItem::Null => Self::Null,
            CellInputItem::Default => Self::Default,
        }
    }
}

/// A cell's new value; `null` takes it back to its value in the database.
#[derive(Debug, Clone, Deserialize, Type)]
pub struct PendingCellItem {
    pub row: u32,
    pub column: u32,
    pub value: Option<CellInputItem>,
}

impl From<PendingCellItem> for spelaion_core::CellEdit {
    fn from(item: PendingCellItem) -> Self {
        Self {
            row: item.row as usize,
            column: item.column as usize,
            value: item.value.map(Into::into),
        }
    }
}

/// A rectangle of the page: rows `firstRow..=lastRow` of the shown `columns`, in order.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BlockItem {
    pub first_row: u32,
    pub last_row: u32,
    pub columns: Vec<u32>,
}

impl From<BlockItem> for spelaion_core::Block {
    fn from(item: BlockItem) -> Self {
        Self {
            first_row: item.first_row as usize,
            last_row: item.last_row as usize,
            columns: item.columns.into_iter().map(|c| c as usize).collect(),
        }
    }
}

/// What a bulk edit does to each cell of the selection.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum BulkActionItem {
    Set { value: CellInputItem },
    FillDown,
    Trim,
    UpperCase,
    LowerCase,
    NewUuid,
    Now,
}

impl From<BulkActionItem> for spelaion_core::BulkAction {
    fn from(item: BulkActionItem) -> Self {
        match item {
            BulkActionItem::Set { value } => Self::Set(value.into()),
            BulkActionItem::FillDown => Self::FillDown,
            BulkActionItem::Trim => Self::Trim,
            BulkActionItem::UpperCase => Self::UpperCase,
            BulkActionItem::LowerCase => Self::LowerCase,
            BulkActionItem::NewUuid => Self::NewUuid,
            BulkActionItem::Now => Self::Now,
        }
    }
}

/// What the user did to a table data page's pending edits (ADR-044); the core keeps them.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PendingEditItem {
    SetCells {
        cells: Vec<PendingCellItem>,
    },
    /// A keystroke in a cell's text box: typing on in the same cell is one undo step.
    Type {
        cell: PendingCellItem,
    },
    Delete {
        rows: Vec<u32>,
    },
    Revert {
        rows: Vec<u32>,
    },
    Insert {
        values: Vec<CellEditItem>,
    },
    UpdateInsert {
        index: u32,
        values: Vec<CellEditItem>,
    },
    RemoveInsert {
        index: u32,
    },
    Discard,
    Bulk {
        block: BlockItem,
        action: BulkActionItem,
    },
    Paste {
        selection: BlockItem,
        columns: Vec<u32>,
        text: String,
    },
    Undo,
    Redo,
}

fn insert_values(values: Vec<CellEditItem>) -> Vec<(usize, spelaion_core::CellInput)> {
    values
        .into_iter()
        .map(|v| {
            (
                v.column as usize,
                match v.value {
                    Some(text) => spelaion_core::CellInput::Text(text),
                    None => spelaion_core::CellInput::Null,
                },
            )
        })
        .collect()
}

impl From<PendingEditItem> for spelaion_core::PendingEdit {
    fn from(item: PendingEditItem) -> Self {
        let rows = |rows: Vec<u32>| rows.into_iter().map(|r| r as usize).collect();
        match item {
            PendingEditItem::SetCells { cells } => {
                Self::SetCells(cells.into_iter().map(Into::into).collect())
            }
            PendingEditItem::Type { cell } => Self::Type(cell.into()),
            PendingEditItem::Delete { rows: r } => Self::Delete(rows(r)),
            PendingEditItem::Revert { rows: r } => Self::Revert(rows(r)),
            PendingEditItem::Insert { values } => Self::Insert(insert_values(values)),
            PendingEditItem::UpdateInsert { index, values } => Self::UpdateInsert {
                index: index as usize,
                values: insert_values(values),
            },
            PendingEditItem::RemoveInsert { index } => Self::RemoveInsert(index as usize),
            PendingEditItem::Discard => Self::Discard,
            PendingEditItem::Bulk { block, action } => Self::Bulk {
                block: block.into(),
                action: action.into(),
            },
            PendingEditItem::Paste {
                selection,
                columns,
                text,
            } => Self::Paste {
                selection: selection.into(),
                columns: columns.into_iter().map(|c| c as usize).collect(),
                text,
            },
            PendingEditItem::Undo => Self::Undo,
            PendingEditItem::Redo => Self::Redo,
        }
    }
}

/// A pending value as the grid draws it: its text (`null` is NULL), or the column's default.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PendingValueItem {
    pub row: u32,
    pub column: u32,
    pub value: Option<String>,
    pub is_default: bool,
}

/// A value of a new row, as typed (`null` is NULL).
#[derive(Debug, Clone, Serialize, Type)]
pub struct CellEditViewItem {
    pub column: u32,
    pub value: Option<String>,
}

/// A table data page's pending edits, as the core holds them, and what the last edit did.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PendingEditsItem {
    pub cells: Vec<PendingValueItem>,
    pub deleted: Vec<u32>,
    pub inserts: Vec<Vec<CellEditViewItem>>,
    pub updated_rows: u32,
    pub can_undo: bool,
    pub can_redo: bool,
    /// Cells, deletions and new rows the last edit changed (or undo / redo restored).
    pub changed: u32,
    /// Pasted values left out past the last row or column.
    pub clipped: u32,
}

/// Bytes are shown in hex up to this size, past it by their length.
const PENDING_BYTES_SHOWN: usize = 4096;

fn input_text(input: &spelaion_core::CellInput) -> (Option<String>, bool) {
    match input {
        spelaion_core::CellInput::Null => (None, false),
        spelaion_core::CellInput::Default => (None, true),
        spelaion_core::CellInput::Text(text) => (Some(text.clone()), false),
        spelaion_core::CellInput::Bytes(bytes) if bytes.len() <= PENDING_BYTES_SHOWN => {
            let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            (Some(format!("\\x{hex}")), false)
        }
        spelaion_core::CellInput::Bytes(bytes) => (Some(format!("({} bytes)", bytes.len())), false),
    }
}

impl PendingEditsItem {
    pub fn new(pending: &spelaion_core::PendingEdits, outcome: spelaion_core::EditOutcome) -> Self {
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        Self {
            cells: pending
                .cells()
                .map(|(row, column, input)| {
                    let (value, is_default) = input_text(input);
                    PendingValueItem {
                        row: count(row),
                        column: count(column),
                        value,
                        is_default,
                    }
                })
                .collect(),
            deleted: pending.deleted().map(count).collect(),
            inserts: pending
                .inserts()
                .iter()
                .map(|values| {
                    values
                        .iter()
                        .map(|(column, input)| CellEditViewItem {
                            column: count(*column),
                            value: input_text(input).0,
                        })
                        .collect()
                })
                .collect(),
            updated_rows: count(pending.updated_rows()),
            can_undo: pending.can_undo(),
            can_redo: pending.can_redo(),
            changed: count(outcome.changed),
            clipped: count(outcome.clipped),
        }
    }
}

/// The user's own column masking patterns (ADR-051).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct UserMaskingItem {
    pub patterns: Vec<String>,
    /// `user.toml` does not load: every column of every connection is masked until it is fixed.
    pub unreadable: bool,
}

/// A masked cell's value, revealed on the user's request (ADR-051).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RevealedCellItem {
    pub column: String,
    /// The value as the grid would show it; `None` for NULL. Cut at
    /// [`RevealedCellItem::MAX_CHARS`] characters.
    pub text: Option<String>,
    /// The value was longer and was cut.
    pub cut: bool,
    pub native_type: String,
}

impl RevealedCellItem {
    /// Longest text shown in the popover.
    pub const MAX_CHARS: usize = 10_000;
}

impl From<spelaion_core::RevealedCell> for RevealedCellItem {
    fn from(cell: spelaion_core::RevealedCell) -> Self {
        let (text, cut) = match cell.value {
            spelaion_driver_api::Value::Null => (None, false),
            value => {
                let text = value.to_string();
                match text.char_indices().nth(Self::MAX_CHARS) {
                    Some((end, _)) => (Some(text[..end].to_string()), true),
                    None => (Some(text), false),
                }
            }
        };
        Self {
            column: cell.column,
            text,
            cut,
            native_type: cell.native_type,
        }
    }
}

/// A cell for the cell viewer: whole up to the core's limit, or withheld until the user asks
/// ("load anyway"); an image only as a `data:` URL of a type the core recognised by its bytes.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CellViewItem {
    pub kind: CellViewKind,
    /// Bytes of the value, or of its text in UTF-8.
    pub size: f64,
    pub binary: bool,
    /// `png`, `jpeg`, `gif` or `webp`, also when withheld.
    pub image: Option<String>,
    /// The extension a file of this value takes.
    pub extension: String,
    /// The text as the grid writes it (`\x…` for bytes).
    pub text: Option<String>,
    /// Pretty-printed when the text is one well-formed XML document.
    pub xml: Option<String>,
    pub image_url: Option<String>,
    /// The size past which a value waits for "load anyway".
    pub limit: f64,
    /// The value read as a geometry, for the map view (ADR-045).
    pub geometry: Option<GeoItem>,
    /// Why a value that is a geometry is not drawn on the map (SDB-213).
    pub map_note: Option<spelaion_core::MapNote>,
}

/// `withheld`: past the limit, shown when asked; `tooBig`: only saved to a file.
#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum CellViewKind {
    Null,
    Text,
    Bytes,
    Withheld,
    TooBig,
}

impl From<spelaion_core::CellView> for CellViewItem {
    fn from(view: spelaion_core::CellView) -> Self {
        use spelaion_core::{CellContent, ImageFormat};
        let (kind, text, xml, image_url) = match view.content {
            CellContent::Null => (CellViewKind::Null, None, None, None),
            CellContent::Text { text, xml } => (CellViewKind::Text, Some(text), xml, None),
            CellContent::Bytes { text, image_url } => {
                (CellViewKind::Bytes, Some(text), None, image_url)
            }
            CellContent::Withheld => (CellViewKind::Withheld, None, None, None),
            CellContent::TooBig => (CellViewKind::TooBig, None, None, None),
        };
        Self {
            kind,
            size: view.size as f64,
            binary: view.binary,
            image: view.image.map(|format| {
                match format {
                    ImageFormat::Png => "png",
                    ImageFormat::Jpeg => "jpeg",
                    ImageFormat::Gif => "gif",
                    ImageFormat::Webp => "webp",
                }
                .to_string()
            }),
            extension: view.extension.to_string(),
            text,
            xml,
            image_url,
            limit: spelaion_core::VIEW_LIMIT as f64,
            geometry: view.geometry.map(GeoItem::from),
            map_note: view.map_note,
        }
    }
}

/// One group of a result's rows (the grouping panel): its values and how many rows have them.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct GroupItem {
    /// The value of each grouped column, as the database's own text; `null` is NULL. A long
    /// value is cut (it ends in "…").
    pub key: Vec<Option<String>>,
    /// Rows in the group (f64 holds every count up to 2^53 exactly).
    pub count: f64,
    /// The position in the current view of the group's first row: what "filter to this
    /// group" names it by.
    pub first_row: f64,
}

/// The groups of a result's current view, as the core counted them.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct GroupingItem {
    /// The largest groups first, at most `max_groups` of them.
    pub groups: Vec<GroupItem>,
    /// Rows of the view: what a group's percent is of.
    pub rows: f64,
    /// Groups there are (with "duplicates only", those of more than one row).
    pub total_groups: f64,
    /// Different groups told apart, whatever "duplicates only" says.
    pub distinct: f64,
    /// Rows left out of every group because too many groups were already being counted.
    pub uncounted_rows: f64,
    /// The view the groups belong to, sent back with "filter to this group".
    pub generation: f64,
    /// The most groups the core returns.
    pub max_groups: u32,
}

impl From<spelaion_core::GroupCounts> for GroupingItem {
    fn from(grouping: spelaion_core::GroupCounts) -> Self {
        Self {
            groups: grouping
                .groups
                .into_iter()
                .map(|group| GroupItem {
                    key: group.key,
                    count: group.count as f64,
                    first_row: group.first_row as f64,
                })
                .collect(),
            rows: grouping.rows as f64,
            total_groups: grouping.total_groups as f64,
            distinct: grouping.distinct as f64,
            uncounted_rows: grouping.uncounted_rows as f64,
            generation: grouping.generation as f64,
            max_groups: u32::try_from(spelaion_core::MAX_GROUPS_RETURNED).unwrap_or(u32::MAX),
        }
    }
}

/// A result filtered to one group: the column filters now in force (the ones there were and
/// one condition per grouped column, written by the core) and the rows left.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct GroupFilterOutcome {
    pub filters: Vec<ColumnFilterItem>,
    /// How the filters are now read (a group's conditions all hold, and case is matched).
    pub mode: FilterModeItem,
    pub rows: u32,
    pub total: u32,
    /// Filters in force before were read ignoring case and now match it (SDB-410).
    pub case_switched: bool,
}

/// Rows left after filtering a result, out of all it has.
#[derive(Debug, Clone, Copy, Serialize, Type)]
pub struct FilterOutcome {
    pub rows: u32,
    pub total: u32,
}

/// A piece of a script, in UTF-8 bytes like every position the core gives.
#[derive(Debug, Clone, Copy, Serialize, Type)]
pub struct TextSpan {
    pub start: u32,
    pub end: u32,
}

pub(crate) fn text_span(span: spelaion_driver_api::StatementSpan) -> TextSpan {
    TextSpan {
        start: u32::try_from(span.start).unwrap_or(u32::MAX),
        end: u32::try_from(span.end).unwrap_or(u32::MAX),
    }
}

/// One statement of a script in the editor's outline.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct OutlineEntryItem {
    /// The statement, in bytes of the script.
    pub span: TextSpan,
    /// The line it starts on, from 1.
    pub line: u32,
    /// How it starts, on one line.
    pub summary: String,
}

/// The statements of a script, as the core's splitter reads it.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct OutlineItem {
    /// The first statements, in order (the core bounds how many).
    pub entries: Vec<OutlineEntryItem>,
    /// How many statements the script has.
    pub total: u32,
}

impl From<spelaion_core::Outline> for OutlineItem {
    fn from(outline: spelaion_core::Outline) -> Self {
        Self {
            entries: outline
                .entries
                .into_iter()
                .map(|entry| OutlineEntryItem {
                    span: text_span(entry.span),
                    line: u32::try_from(entry.line).unwrap_or(u32::MAX),
                    summary: entry.summary,
                })
                .collect(),
            total: u32::try_from(outline.total).unwrap_or(u32::MAX),
        }
    }
}

impl From<spelaion_driver_api::StatementSpan> for TextSpan {
    fn from(span: spelaion_driver_api::StatementSpan) -> Self {
        text_span(span)
    }
}

/// What the editor's Run will send: the statement under the cursor, the selection, or the
/// whole script (a tab with no connection).
#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum RunKindItem {
    Statement,
    Selection,
    Script,
}

/// What Run will send and the statements in it, as the core reads them.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RunTargetItem {
    pub kind: RunKindItem,
    /// The text Run sends; `null` when there is nothing to run.
    pub span: Option<TextSpan>,
    /// The statements of that text, in bytes of the script.
    pub statements: Vec<TextSpan>,
}

impl From<spelaion_core::RunTarget> for RunTargetItem {
    fn from(target: spelaion_core::RunTarget) -> Self {
        Self {
            kind: match target.kind {
                spelaion_core::RunKind::Statement => RunKindItem::Statement,
                spelaion_core::RunKind::Selection => RunKindItem::Selection,
                spelaion_core::RunKind::Script => RunKindItem::Script,
            },
            span: target.span.map(text_span),
            statements: target.statements.into_iter().map(text_span).collect(),
        }
    }
}

/// Some statements of a script as text to run, written by the core: what is left out is
/// blank, so a position in `text` is one in the script.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PickedTextItem {
    pub text: String,
    /// Where `text` starts and ends in the script, in UTF-8 bytes.
    pub span: TextSpan,
    pub statements: u32,
}

/// What Ctrl+Enter runs: the text the core wrote for the statement under the cursor, and that
/// statement's own place in the script (flashed in the editor).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct StatementToRunItem {
    pub picked: PickedTextItem,
    pub statement: TextSpan,
}

impl From<spelaion_core::PickedText> for PickedTextItem {
    fn from(picked: spelaion_core::PickedText) -> Self {
        Self {
            span: text_span(spelaion_driver_api::StatementSpan {
                start: picked.start,
                end: picked.end,
            }),
            statements: u32::try_from(picked.statements).unwrap_or(u32::MAX),
            text: picked.text,
        }
    }
}

/// Rows of a result by position, and the columns taken from each, in order (the grid leaves
/// out the columns it hides).
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CellRange {
    pub first_row: u32,
    pub rows: u32,
    pub columns: Vec<u32>,
    #[serde(default)]
    pub selected_rows: Option<Vec<u32>>,
}

/// What testing a connection from its form gives (ADR-032). The steps arrive as they change
/// through the command's channel; this is the end.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ConnectionTestOutcome {
    Tested {
        report: TestReportItem,
        /// The connection's TLS does not check its server (SDB-395), from its resolved form.
        tls_warning: Option<TlsWarningItem>,
    },
    /// The repository `root` is not trusted: ask before resolving anything.
    Untrusted { root: String },
    /// A repository connection or tunnel is new or changed since it was trusted (ADR-022).
    Changed {
        item: String,
        new: bool,
        fields: Vec<FieldChangeItem>,
        root: String,
    },
    /// Personal `${user.…}` variables to ask for first (ADR-022).
    MissingVariables { names: Vec<String> },
}

impl ConnectionTestOutcome {
    pub fn changed(root: std::path::PathBuf, change: spelaion_config::ItemChange) -> Self {
        Self::Changed {
            item: change.item,
            new: change.new,
            fields: change
                .fields
                .into_iter()
                .map(|f| FieldChangeItem {
                    field: f.field,
                    before: f.before,
                    after: f.after,
                })
                .collect(),
            root: root.to_string_lossy().into_owned(),
        }
    }
}

/// The end of a connection test: its steps and the diagnostics to copy, redacted by the core.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TestReportItem {
    pub ok: bool,
    pub stopped: bool,
    pub network_only: bool,
    pub server_version: Option<String>,
    pub steps: Vec<TestStepItem>,
    pub diagnostics: String,
}

impl From<spelaion_core::TestReport> for TestReportItem {
    fn from(report: spelaion_core::TestReport) -> Self {
        Self {
            ok: report.ok,
            stopped: report.stopped,
            network_only: match report.scope {
                spelaion_core::TestScope::Full => false,
                spelaion_core::TestScope::Network => true,
            },
            server_version: report.server_version,
            steps: report.steps.iter().map(TestStepItem::from).collect(),
            diagnostics: report.diagnostics,
        }
    }
}

/// One line of the connection test's log.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TestStepItem {
    pub kind: TestStepKindItem,
    pub status: TestStepStatusItem,
    pub failure: Option<TestFailureItem>,
    pub elapsed_ms: Option<u32>,
    /// The core's English line, for anything the UI does not translate.
    pub title: String,
    /// An SSH hop's: what its key exchange agreed (SDB-564).
    pub agreed: Option<HopAlgorithmsItem>,
    /// What the network profile's program wrote (ADR-076), bounded and redacted by the core.
    pub output: Option<String>,
}

/// What an SSH hop agreed with its server, as the core reports it (SDB-564).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HopAlgorithmsItem {
    pub kex: String,
    pub host_key: String,
    pub to_server: HopDirectionItem,
    pub from_server: HopDirectionItem,
}

/// One direction of a hop's traffic: its cipher, and its MAC unless the cipher authenticates
/// the data itself.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HopDirectionItem {
    pub cipher: String,
    pub mac: PacketMacItem,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PacketMacItem {
    /// An authenticated cipher (ChaCha20-Poly1305, AES-GCM): no MAC is used.
    InCipher,
    Mac {
        name: String,
    },
}

impl From<&spelaion_ssh::HopAlgorithms> for HopAlgorithmsItem {
    fn from(agreed: &spelaion_ssh::HopAlgorithms) -> Self {
        let direction = |d: &spelaion_ssh::Direction| HopDirectionItem {
            cipher: d.cipher.clone(),
            mac: match &d.mac {
                spelaion_ssh::PacketMac::InCipher => PacketMacItem::InCipher,
                spelaion_ssh::PacketMac::Mac(name) => PacketMacItem::Mac { name: name.clone() },
            },
        };
        Self {
            kex: agreed.kex.clone(),
            host_key: agreed.host_key.clone(),
            to_server: direction(&agreed.to_server),
            from_server: direction(&agreed.from_server),
        }
    }
}

impl From<&spelaion_core::TestStep> for TestStepItem {
    fn from(step: &spelaion_core::TestStep) -> Self {
        use spelaion_core::{StepKind, StepStatus};
        Self {
            kind: match &step.kind {
                StepKind::Resolve => TestStepKindItem::Resolve,
                StepKind::SessionSetup => TestStepKindItem::SessionSetup,
                StepKind::ReadBarrier => TestStepKindItem::ReadBarrier,
                StepKind::Before { program } => TestStepKindItem::Before {
                    program: program.clone(),
                },
                StepKind::Proxy {
                    proxy_type,
                    host,
                    port,
                } => TestStepKindItem::Proxy {
                    proxy_type: proxy_type.clone(),
                    host: host.clone(),
                    port: *port,
                },
                StepKind::Hop {
                    hop,
                    user,
                    host,
                    port,
                    command,
                } => TestStepKindItem::Hop {
                    hop: u32::try_from(*hop).unwrap_or(u32::MAX).saturating_add(1),
                    user: user.clone(),
                    host: host.clone(),
                    port: *port,
                    command: *command,
                },
                StepKind::Ssm { target, region } => TestStepKindItem::Ssm {
                    target: target.clone(),
                    region: region.clone(),
                },
                StepKind::Kubernetes {
                    resource,
                    context,
                    namespace,
                } => TestStepKindItem::Kubernetes {
                    resource: resource.clone(),
                    context: context.clone(),
                    namespace: namespace.clone(),
                },
                StepKind::Target { host, port } => TestStepKindItem::Target {
                    host: host.clone(),
                    port: *port,
                },
                StepKind::Database {
                    engine,
                    database,
                    user,
                    file,
                } => TestStepKindItem::Database {
                    engine: engine.clone(),
                    database: database.clone(),
                    user: user.clone(),
                    file: *file,
                },
            },
            status: match step.status {
                StepStatus::Pending => TestStepStatusItem::Pending,
                StepStatus::Running => TestStepStatusItem::Running,
                StepStatus::Ok => TestStepStatusItem::Ok,
                StepStatus::Failed => TestStepStatusItem::Failed,
                StepStatus::Skipped => TestStepStatusItem::Skipped,
                StepStatus::Stopped => TestStepStatusItem::Stopped,
            },
            failure: step.failure.as_ref().map(|f| TestFailureItem {
                kind: f.kind.into(),
                message: f.message.clone(),
                hint: f.kind.hint().to_string(),
            }),
            elapsed_ms: step
                .elapsed
                .map(|e| u32::try_from(e.as_millis()).unwrap_or(u32::MAX)),
            title: step.title(),
            agreed: step.agreed.as_ref().map(HopAlgorithmsItem::from),
            output: step.output.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TestStepKindItem {
    Resolve,
    SessionSetup,
    /// Oracle's read barrier (ADR-092, SDB-477).
    ReadBarrier,
    /// The program the network profile runs first (ADR-076).
    Before {
        program: String,
    },
    Proxy {
        proxy_type: String,
        host: String,
        port: u16,
    },
    /// `hop` counts from 1.
    Hop {
        hop: u32,
        user: String,
        host: String,
        port: u16,
        command: bool,
    },
    Kubernetes {
        resource: String,
        context: Option<String>,
        namespace: Option<String>,
    },
    Ssm {
        target: String,
        region: Option<String>,
    },
    Target {
        host: String,
        port: u16,
    },
    Database {
        engine: String,
        database: String,
        user: String,
        file: bool,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum TestStepStatusItem {
    Pending,
    Running,
    Ok,
    Failed,
    Skipped,
    Stopped,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TestFailureItem {
    pub kind: FailureKindItem,
    pub message: String,
    /// The core's English hint; the UI shows its translation of `kind`.
    pub hint: String,
}

#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum FailureKindItem {
    Config,
    PasswordRequired,
    KeychainEmpty,
    Cancelled,
    ProxyAuth,
    SshAuth,
    HostUnreachable,
    HostKeyChanged,
    HostKeyRejected,
    DbAuth,
    DbNotFound,
    Tls,
    Timeout,
    Kubernetes,
    Before,
    Ssm,
    OracleWritable,
    OracleNoReadOnlyUsers,
    OracleCommonUser,
    OracleMissingGrant,
    OracleLinks,
    OracleUserJava,
    OracleHostAces,
    OracleLibraries,
    OracleCheckFailed,
    Other,
}

impl From<spelaion_core::FailureKind> for FailureKindItem {
    fn from(kind: spelaion_core::FailureKind) -> Self {
        use spelaion_core::FailureKind;
        match kind {
            FailureKind::Config => Self::Config,
            FailureKind::PasswordRequired => Self::PasswordRequired,
            FailureKind::KeychainEmpty => Self::KeychainEmpty,
            FailureKind::Cancelled => Self::Cancelled,
            FailureKind::ProxyAuth => Self::ProxyAuth,
            FailureKind::SshAuth => Self::SshAuth,
            FailureKind::HostUnreachable => Self::HostUnreachable,
            FailureKind::HostKeyChanged => Self::HostKeyChanged,
            FailureKind::HostKeyRejected => Self::HostKeyRejected,
            FailureKind::DbAuth => Self::DbAuth,
            FailureKind::DbNotFound => Self::DbNotFound,
            FailureKind::Tls => Self::Tls,
            FailureKind::Timeout => Self::Timeout,
            FailureKind::Kubernetes => Self::Kubernetes,
            FailureKind::Before => Self::Before,
            FailureKind::Ssm => Self::Ssm,
            FailureKind::OracleWritable => Self::OracleWritable,
            FailureKind::OracleNoReadOnlyUsers => Self::OracleNoReadOnlyUsers,
            FailureKind::OracleCommonUser => Self::OracleCommonUser,
            FailureKind::OracleMissingGrant => Self::OracleMissingGrant,
            FailureKind::OracleLinks => Self::OracleLinks,
            FailureKind::OracleUserJava => Self::OracleUserJava,
            FailureKind::OracleHostAces => Self::OracleHostAces,
            FailureKind::OracleLibraries => Self::OracleLibraries,
            FailureKind::OracleCheckFailed => Self::OracleCheckFailed,
            FailureKind::Other => Self::Other,
        }
    }
}

// --- The MCP server page (ADR-033) ---------------------------------------------------------

/// Where the `spelaiondb` the clients will run was found.
#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum McpCliSourceItem {
    Bundled,
    Path,
    Override,
}

impl From<spelaion_config::mcp_clients::CliSource> for McpCliSourceItem {
    fn from(source: spelaion_config::mcp_clients::CliSource) -> Self {
        use spelaion_config::mcp_clients::CliSource;
        match source {
            CliSource::Bundled => Self::Bundled,
            CliSource::Path => Self::Path,
            CliSource::Override => Self::Override,
        }
    }
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct McpCliItem {
    pub path: String,
    pub source: McpCliSourceItem,
}

#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum McpInstallStateItem {
    NoFile,
    NotInstalled,
    Installed,
    Different,
    /// It runs a command that is there only while the app is open.
    Fleeting,
    Unreadable,
}

/// The MCP page's state (ADR-104), as the core decides it: never "running", which nothing here
/// can prove.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum McpServerStateItem {
    NotSetUp,
    SetUp {
        clients: u32,
    },
    Called {
        #[specta(type = specta_typescript::Number)]
        at_ms: i64,
        client: String,
        clients: u32,
    },
}

impl From<spelaion_core::McpServerState> for McpServerStateItem {
    fn from(state: spelaion_core::McpServerState) -> Self {
        use spelaion_core::McpServerState;
        match state {
            McpServerState::NotSetUp => Self::NotSetUp,
            McpServerState::SetUp { clients } => Self::SetUp { clients },
            McpServerState::Called {
                at_ms,
                client,
                clients,
            } => Self::Called {
                at_ms,
                client,
                clients,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum McpConfigLanguageItem {
    Json,
    Toml,
}

/// One AI client's card.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct McpClientItem {
    pub id: String,
    pub name: String,
    pub path: String,
    pub state: McpInstallStateItem,
    /// Why the file cannot be read, if it cannot.
    pub problem: Option<String>,
    /// The whole configuration, to copy into the file by hand.
    pub manual_config: String,
    pub manual_language: McpConfigLanguageItem,
    /// `claude mcp add …`, for Claude Code.
    pub add_command: Option<String>,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct McpClientsItem {
    /// `None`: no `spelaiondb` that lasts was found, so nothing can be installed.
    pub cli: Option<McpCliItem>,
    pub clients: Vec<McpClientItem>,
}

#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum McpDiffKindItem {
    Same,
    Added,
    Removed,
    Gap,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct McpDiffLineItem {
    pub kind: McpDiffKindItem,
    pub text: String,
    /// Lines left out, for a gap.
    pub skipped: u32,
}

impl From<spelaion_config::mcp_clients::DiffLine> for McpDiffLineItem {
    fn from(line: spelaion_config::mcp_clients::DiffLine) -> Self {
        use spelaion_config::mcp_clients::DiffLine;
        let (kind, text, skipped) = match line {
            DiffLine::Same(text) => (McpDiffKindItem::Same, text, 0),
            DiffLine::Added(text) => (McpDiffKindItem::Added, text, 0),
            DiffLine::Removed(text) => (McpDiffKindItem::Removed, text, 0),
            DiffLine::Gap(n) => (
                McpDiffKindItem::Gap,
                String::new(),
                u32::try_from(n).unwrap_or(u32::MAX),
            ),
        };
        Self {
            kind,
            text,
            skipped,
        }
    }
}

/// The change to our entry in one client's file, shown before it is written.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct McpInstallPlanItem {
    pub client: String,
    pub path: String,
    /// The file does not exist yet.
    pub creates: bool,
    /// Our entry goes, since there is no command to give it.
    pub removes: bool,
    pub diff: Vec<McpDiffLineItem>,
    /// Sent back to write exactly this change.
    pub fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct McpInstallDoneItem {
    /// Where the previous file was kept, if there was one.
    pub backup: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ToolOutputItem {
    Json,
    Toon,
}

impl From<spelaion_core::ToolOutput> for ToolOutputItem {
    fn from(format: spelaion_core::ToolOutput) -> Self {
        match format {
            spelaion_core::ToolOutput::Json => Self::Json,
            spelaion_core::ToolOutput::Toon => Self::Toon,
        }
    }
}

impl From<ToolOutputItem> for spelaion_core::ToolOutput {
    fn from(format: ToolOutputItem) -> Self {
        match format {
            ToolOutputItem::Json => Self::Json,
            ToolOutputItem::Toon => Self::Toon,
        }
    }
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct McpSettingsItem {
    pub read_only: bool,
    pub output_format: ToolOutputItem,
}

#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum McpVisibilityItem {
    Visible,
    NotExposed,
    Untrusted,
    /// The engine has no agents' barrier yet (ADR-056).
    NoAgents,
}

#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum McpAccessKindItem {
    ReadOnly,
    ReadWrite,
    /// A person approves each write (ADR-071).
    WriteAfterApproval,
}

#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum McpReadOnlyReasonItem {
    AllAgents,
    ConnectionOverride,
    Connection,
    WritesDenied,
    /// The engine cannot run agents' writes yet (`runs_agent_writes`).
    EngineWithoutWrites,
}

/// What agents can do on one connection, as the core decides it.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct McpAccessItem {
    /// Its folder (ADR-075): the repository's canonical root, none for a personal connection.
    pub folder: Option<String>,
    pub id: String,
    pub name: String,
    pub engine: String,
    pub personal: bool,
    pub visibility: McpVisibilityItem,
    /// For a visible connection.
    pub access: Option<McpAccessKindItem>,
    pub reason: Option<McpReadOnlyReasonItem>,
    /// Scope of the local write restriction and whether it was read successfully.
    pub restriction_workspace: Option<String>,
    pub read_only_override: Option<bool>,
    pub kind: Option<ConnectionTypeItem>,
    /// The functions its file lets agents call besides the engine's own (ADR-072,
    /// `[mcp] functions`), as written there. A repository's connection changes them in the
    /// repository's file, never from this page.
    pub functions: Vec<String>,
}

impl McpAccessItem {
    pub fn new(connection: spelaion_core::ConnectionAgents) -> Self {
        use spelaion_core::{AgentAccess, AgentView, ReadOnlyBecause};
        let entry = &connection.entry;
        let (visibility, access, reason) = match connection.view {
            AgentView::NotExposed => (McpVisibilityItem::NotExposed, None, None),
            AgentView::UntrustedRepository => (McpVisibilityItem::Untrusted, None, None),
            AgentView::EngineWithoutBarrier | AgentView::FileFolder => {
                (McpVisibilityItem::NoAgents, None, None)
            }
            AgentView::Visible(AgentAccess::ReadWrite) => (
                McpVisibilityItem::Visible,
                Some(McpAccessKindItem::ReadWrite),
                None,
            ),
            AgentView::Visible(AgentAccess::WriteAfterApproval) => (
                McpVisibilityItem::Visible,
                Some(McpAccessKindItem::WriteAfterApproval),
                None,
            ),
            AgentView::Visible(AgentAccess::ReadOnly(because)) => (
                McpVisibilityItem::Visible,
                Some(McpAccessKindItem::ReadOnly),
                Some(match because {
                    ReadOnlyBecause::AllAgents => McpReadOnlyReasonItem::AllAgents,
                    ReadOnlyBecause::ConnectionOverride => {
                        McpReadOnlyReasonItem::ConnectionOverride
                    }
                    ReadOnlyBecause::Connection => McpReadOnlyReasonItem::Connection,
                    ReadOnlyBecause::WritesDenied => McpReadOnlyReasonItem::WritesDenied,
                    ReadOnlyBecause::EngineWithoutWrites => {
                        McpReadOnlyReasonItem::EngineWithoutWrites
                    }
                }),
            ),
        };
        Self {
            folder: connection
                .key
                .folder()
                .map(|folder| folder.display().to_string()),
            id: entry.id.to_string(),
            name: entry.name(),
            engine: entry.file.engine.as_str().into(),
            personal: entry.id.source == spelaion_config::Source::User,
            visibility,
            access,
            reason,
            kind: connection.kind.as_ref().map(ConnectionTypeItem::from),
            restriction_workspace: connection.override_scope,
            read_only_override: connection.read_only_override,
            functions: entry.file.mcp.functions.clone(),
        }
    }
}

/// Whose connections a group of the MCP page's Security tab holds (ADR-075).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum McpFolderItem {
    /// An open repository folder: its canonical root, the path it was opened as, and whether
    /// it is trusted.
    Repository {
        root: String,
        path: String,
        trusted: bool,
    },
    /// The personal connections, which every MCP server serves.
    Personal,
}

/// One open folder's connections, or the personal ones, with what agents can do on each as
/// that folder decides it.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct McpAccessGroupItem {
    pub folder: McpFolderItem,
    pub connections: Vec<McpAccessItem>,
}

impl From<spelaion_core::FolderAgents> for McpAccessGroupItem {
    fn from(group: spelaion_core::FolderAgents) -> Self {
        Self {
            folder: match group.folder {
                spelaion_core::AgentFolder::Repository {
                    root,
                    path,
                    trusted,
                } => McpFolderItem::Repository {
                    root: root.display().to_string(),
                    path: path.display().to_string(),
                    trusted,
                },
                spelaion_core::AgentFolder::Personal => McpFolderItem::Personal,
            },
            connections: group
                .connections
                .into_iter()
                .map(McpAccessItem::new)
                .collect(),
        }
    }
}

// --- The MCP activity (ADR-033) -----------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum AuditStatusItem {
    Ok,
    Error,
    Refused,
    Cleared,
    /// A record whose decision this build does not know (SDB-376).
    Unknown,
}

impl From<spelaion_core::AuditDecision> for AuditStatusItem {
    fn from(decision: spelaion_core::AuditDecision) -> Self {
        use spelaion_core::AuditDecision;
        match decision {
            AuditDecision::Executed => Self::Ok,
            AuditDecision::Failed => Self::Error,
            AuditDecision::Rejected => Self::Refused,
            AuditDecision::Cleared => Self::Cleared,
            AuditDecision::Unknown => Self::Unknown,
        }
    }
}

impl From<AuditStatusItem> for spelaion_core::AuditDecision {
    fn from(status: AuditStatusItem) -> Self {
        match status {
            AuditStatusItem::Ok => Self::Executed,
            AuditStatusItem::Error => Self::Failed,
            AuditStatusItem::Refused => Self::Rejected,
            AuditStatusItem::Cleared => Self::Cleared,
            AuditStatusItem::Unknown => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AuditFilterItem {
    pub search: String,
    pub tool: Option<String>,
    pub status: Option<AuditStatusItem>,
    pub session: Option<String>,
    /// Only one folder's entries, or only those with none (ADR-075).
    pub folder: Option<AuditFolderItem>,
    /// Only the calls refused for this reason (ADR-072, point 7).
    pub refusal: Option<AuditRefusalItem>,
}

/// The folder the Activity tab keeps (ADR-075).
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AuditFolderItem {
    /// Entries of this folder: its canonical root, as the log records it.
    Folder { root: String },
    /// Entries with no folder: on a personal connection, or written before 0.17.
    NoFolder,
}

impl From<AuditFilterItem> for spelaion_core::AuditFilter {
    fn from(f: AuditFilterItem) -> Self {
        Self {
            search: f.search,
            tool: f.tool,
            decision: f.status.map(Into::into),
            session: f.session,
            folder: f.folder.map(|folder| match folder {
                AuditFolderItem::Folder { root } => spelaion_core::AuditFolder::Folder(root),
                AuditFolderItem::NoFolder => spelaion_core::AuditFolder::NoFolder,
            }),
            code: f.refusal.map(|refusal| match refusal {
                AuditRefusalItem::FunctionNotListed => {
                    spelaion_core::FailureCode::FunctionNotListed
                }
            }),
        }
    }
}

/// Why a refused call was refused, for the Activity tab's filter (ADR-072, point 7).
#[derive(Debug, Clone, Copy, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum AuditRefusalItem {
    /// It called a function that is not on the list of functions agents may call.
    FunctionNotListed,
}

/// How many calls of one function agents were refused on one connection (ADR-072, point 7),
/// as the core counts them. `function` is an agent's text: shown as text.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RefusedFunctionItem {
    /// The connection's folder (ADR-075); null for a personal connection.
    pub folder: Option<String>,
    pub connection: String,
    pub function: String,
    #[specta(type = specta_typescript::Number)]
    pub count: i64,
}

impl From<spelaion_core::RefusedFunctionCount> for RefusedFunctionItem {
    fn from(count: spelaion_core::RefusedFunctionCount) -> Self {
        Self {
            folder: count.folder,
            connection: count.connection,
            function: count.function,
            count: count.count,
        }
    }
}

/// Whether the connection form's name is free where it would be saved (ADR-116): the core's
/// answer, with saving's own rule; `name` is the other connection's name.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ConnectionNameCheckItem {
    Free,
    Taken { name: String },
}

impl From<spelaion_config::ConnectionNameCheck> for ConnectionNameCheckItem {
    fn from(check: spelaion_config::ConnectionNameCheck) -> Self {
        match check {
            spelaion_config::ConnectionNameCheck::Free => Self::Free,
            spelaion_config::ConnectionNameCheck::Taken { name } => Self::Taken { name },
        }
    }
}

/// A field of the connection form that keeps it from being saved or tested (SDB-741).
#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ConnectionFieldItem {
    Name,
    Host,
    Database,
    User,
    PasswordVariable,
    KubernetesResource,
}

impl From<spelaion_config::ConnectionField> for ConnectionFieldItem {
    fn from(field: spelaion_config::ConnectionField) -> Self {
        match field {
            spelaion_config::ConnectionField::Name => Self::Name,
            spelaion_config::ConnectionField::Host => Self::Host,
            spelaion_config::ConnectionField::Database => Self::Database,
            spelaion_config::ConnectionField::User => Self::User,
            spelaion_config::ConnectionField::PasswordVariable => Self::PasswordVariable,
            spelaion_config::ConnectionField::KubernetesResource => Self::KubernetesResource,
        }
    }
}

/// Why it does: it is empty and needed, or what it says cannot be used.
#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum FieldReasonItem {
    Missing,
    Unusable,
}

/// One field of the connection form to fill in or to correct: the form says it beside the field.
#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FieldProblemItem {
    pub field: ConnectionFieldItem,
    pub reason: FieldReasonItem,
}

impl From<spelaion_config::FieldProblem> for FieldProblemItem {
    fn from(problem: spelaion_config::FieldProblem) -> Self {
        Self {
            field: problem.field.into(),
            reason: match problem.reason {
                spelaion_config::FieldReason::Missing => FieldReasonItem::Missing,
                spelaion_config::FieldReason::Unusable => FieldReasonItem::Unusable,
            },
        }
    }
}

/// An entry of the connection form's functions the core refuses (ADR-072, point 3).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FunctionEntryProblemItem {
    /// Its line in the field, from 0.
    pub line: u32,
    pub message: String,
}

impl From<spelaion_config::FunctionEntryProblem> for FunctionEntryProblemItem {
    fn from(problem: spelaion_config::FunctionEntryProblem) -> Self {
        Self {
            line: u32::try_from(problem.line).unwrap_or(u32::MAX),
            message: problem.message,
        }
    }
}

/// One MCP call, with its secrets already masked by the core.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AuditEventItem {
    #[specta(type = specta_typescript::Number)]
    pub id: i64,
    #[specta(type = specta_typescript::Number)]
    pub at_ms: i64,
    pub session: Option<String>,
    pub client: String,
    pub connection: String,
    pub tool: Option<String>,
    pub statement: String,
    pub status: AuditStatusItem,
    #[specta(type = Option<specta_typescript::Number>)]
    pub rows: Option<i64>,
    #[specta(type = Option<specta_typescript::Number>)]
    pub duration_ms: Option<i64>,
    pub detail: Option<String>,
    /// The connection's folder (ADR-075); none for a personal connection, and for entries
    /// written before 0.17.
    pub folder: Option<String>,
    /// The database the statement ran in (SDB-32), where the engine has one to tell apart from
    /// the connection; none otherwise, and for entries written before 0.18.
    pub database: Option<String>,
    /// What kind of call it was, from its tool (SDB-32): read, write or catalog.
    pub action: AuditActionItem,
    /// How asking the person to approve this write ended (ADR-071, point 12); none where no
    /// approval was asked.
    pub approval: Option<AuditApprovalItem>,
}

/// How asking a person to approve an agent's write ended, as the audit keeps it (ADR-071).
#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum AuditApprovalItem {
    Approved,
    Denied,
    NoApp,
    Refused,
    TooManyWaiting,
    Lost,
    UnreadableAnswer,
    NoAnswer,
    Withdrawn,
    /// Written by a newer version.
    Unknown,
}

impl From<spelaion_core::AuditApproval> for AuditApprovalItem {
    fn from(approval: spelaion_core::AuditApproval) -> Self {
        use spelaion_core::AuditApproval;
        match approval {
            AuditApproval::Approved => Self::Approved,
            AuditApproval::Denied => Self::Denied,
            AuditApproval::NoApp => Self::NoApp,
            AuditApproval::Refused => Self::Refused,
            AuditApproval::TooManyWaiting => Self::TooManyWaiting,
            AuditApproval::Lost => Self::Lost,
            AuditApproval::UnreadableAnswer => Self::UnreadableAnswer,
            AuditApproval::NoAnswer => Self::NoAnswer,
            AuditApproval::Withdrawn => Self::Withdrawn,
            AuditApproval::Unknown => Self::Unknown,
        }
    }
}

/// What kind of call an MCP entry records (SDB-32), as the core reads it from the tool.
#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum AuditActionItem {
    Read,
    Write,
    Catalog,
    Unknown,
}

impl From<spelaion_core::audit::AuditAction> for AuditActionItem {
    fn from(action: spelaion_core::audit::AuditAction) -> Self {
        use spelaion_core::audit::AuditAction;
        match action {
            AuditAction::Read => AuditActionItem::Read,
            AuditAction::Write => AuditActionItem::Write,
            AuditAction::Catalog => AuditActionItem::Catalog,
            AuditAction::Unknown => AuditActionItem::Unknown,
        }
    }
}

impl From<spelaion_core::AuditRecord> for AuditEventItem {
    fn from(record: spelaion_core::AuditRecord) -> Self {
        let e = spelaion_core::audit::redacted(&record.entry);
        let action = spelaion_core::audit::action(e.tool.as_deref()).into();
        Self {
            id: record.id,
            at_ms: e.at_ms,
            session: e.session,
            client: e.client,
            connection: e.connection,
            tool: e.tool,
            statement: e.statement,
            status: e.decision.into(),
            rows: e.rows,
            duration_ms: e.duration_ms,
            detail: e.detail,
            folder: e.folder,
            database: e.database,
            action,
            approval: e.approval.map(AuditApprovalItem::from),
        }
    }
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AuditPageItem {
    pub events: Vec<AuditEventItem>,
    /// How many the filter keeps in all.
    #[specta(type = specta_typescript::Number)]
    pub total: i64,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AuditSessionItem {
    pub session: String,
    pub client: String,
    #[specta(type = specta_typescript::Number)]
    pub started_ms: i64,
    #[specta(type = specta_typescript::Number)]
    pub ended_ms: i64,
    #[specta(type = specta_typescript::Number)]
    pub calls: i64,
    #[specta(type = specta_typescript::Number)]
    pub refused: i64,
    #[specta(type = specta_typescript::Number)]
    pub failed: i64,
}

impl From<spelaion_core::AuditSession> for AuditSessionItem {
    fn from(s: spelaion_core::AuditSession) -> Self {
        Self {
            session: s.session,
            client: s.client,
            started_ms: s.started_ms,
            ended_ms: s.ended_ms,
            calls: s.calls,
            refused: s.refused,
            failed: s.failed,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum AuditFormatItem {
    Csv,
    Json,
}

/// Character encoding of an exported file (see `spelaion_core::TextEncoding`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum TextEncodingItem {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Windows1252,
}

impl From<TextEncodingItem> for spelaion_core::TextEncoding {
    fn from(item: TextEncodingItem) -> Self {
        match item {
            TextEncodingItem::Utf8 => Self::Utf8,
            TextEncodingItem::Utf8Bom => Self::Utf8Bom,
            TextEncodingItem::Utf16Le => Self::Utf16Le,
            TextEncodingItem::Windows1252 => Self::Windows1252,
        }
    }
}

/// How an export writes its file (ADR-034). The core checks the delimiter.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ExportFileOptions {
    pub format: TextFormat,
    /// Column names as the first line (CSV and TSV).
    pub header: bool,
    /// One character (CSV only).
    pub delimiter: String,
    pub null_text: String,
    pub escape_formulas: bool,
    pub encoding: TextEncodingItem,
    /// Columns of the result by position, in order (the shown ones); `None`: all.
    pub columns: Option<Vec<u32>>,
    /// The file compressed with gzip (Parquet: its column chunks).
    #[serde(default)]
    pub gzip: bool,
    #[serde(default)]
    pub sql: SqlOptionsItem,
    #[serde(default)]
    pub json: JsonOptionsItem,
}

/// How a SQL export writes its statements (SDB-391); the core checks it.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SqlOptionsItem {
    pub rows_per_insert: u32,
    pub omit_schema: bool,
    /// `upper` or `lower`.
    pub keyword_case: String,
    /// `asIs`, `lower` or `upper`.
    pub name_case: String,
    pub upsert: bool,
}

impl Default for SqlOptionsItem {
    fn default() -> Self {
        Self {
            rows_per_insert: 1,
            omit_schema: false,
            keyword_case: "upper".into(),
            name_case: "asIs".into(),
            upsert: false,
        }
    }
}

impl SqlOptionsItem {
    pub fn options(&self) -> Result<spelaion_core::SqlOptions, String> {
        let options = spelaion_core::SqlOptions {
            rows_per_insert: self.rows_per_insert as usize,
            omit_schema: self.omit_schema,
            keyword_case: match self.keyword_case.as_str() {
                "upper" => spelaion_core::KeywordCase::Upper,
                "lower" => spelaion_core::KeywordCase::Lower,
                other => return Err(format!("{other} is not a keyword case")),
            },
            name_case: match self.name_case.as_str() {
                "asIs" => spelaion_core::NameCase::AsIs,
                "lower" => spelaion_core::NameCase::Lower,
                "upper" => spelaion_core::NameCase::Upper,
                other => return Err(format!("{other} is not a name case")),
            },
            upsert: self.upsert,
        };
        options.check()?;
        Ok(options)
    }
}

/// How JSON and NDJSON write values (SDB-391).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct JsonOptionsItem {
    pub iso_dates: bool,
    pub json_as_json: bool,
}

impl Default for JsonOptionsItem {
    fn default() -> Self {
        Self {
            iso_dates: false,
            json_as_json: true,
        }
    }
}

impl From<JsonOptionsItem> for spelaion_core::JsonOptions {
    fn from(item: JsonOptionsItem) -> Self {
        Self {
            iso_dates: item.iso_dates,
            json_as_json: item.json_as_json,
        }
    }
}

/// How export files are named (SDB-391): `{table}`, `{schema}`, `{database}`, `{date}`,
/// `{time}` and `{timestamp}` (with `timestamp_format`). The core checks and renders it.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FileNamePatternItem {
    pub pattern: String,
    pub timestamp_format: String,
}

impl From<FileNamePatternItem> for spelaion_core::FileNamePattern {
    fn from(item: FileNamePatternItem) -> Self {
        Self {
            pattern: item.pattern,
            timestamp_format: item.timestamp_format,
        }
    }
}

impl ExportFileOptions {
    /// The file's options besides its format, checked by the core.
    pub fn file_options(&self) -> Result<spelaion_core::FileOptions, String> {
        Ok(spelaion_core::FileOptions {
            encoding: self.encoding.into(),
            gzip: self.gzip,
            sql: self.sql.options()?,
            json: self.json.into(),
        })
    }

    pub fn csv(&self) -> Result<spelaion_core::CsvOptions, String> {
        let mut chars = self.delimiter.chars();
        let (Some(delimiter), None) = (chars.next(), chars.next()) else {
            return Err("the delimiter must be exactly one character".into());
        };
        let csv = spelaion_core::CsvOptions {
            delimiter,
            null_text: self.null_text.clone(),
            escape_formulas: self.escape_formulas,
        };
        csv.check()?;
        Ok(csv)
    }
}

/// The export dialog's defaults (SDB-66): what the last export chose, offered by the next.
/// The core checks them before they are saved and reads them back leniently.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ExportDefaultsItem {
    pub format: TextFormat,
    /// CSV's delimiter: one character.
    pub delimiter: String,
    pub header: bool,
    pub null_text: String,
    pub encoding: TextEncodingItem,
    pub escape_formulas: bool,
    pub gzip: bool,
    pub names: FileNamePatternItem,
    pub sql: SqlOptionsItem,
    pub json: JsonOptionsItem,
}

impl From<spelaion_core::ExportDefaults> for ExportDefaultsItem {
    fn from(defaults: spelaion_core::ExportDefaults) -> Self {
        use spelaion_core::{ExportFileFormat, KeywordCase, NameCase, TextEncoding};
        Self {
            format: match defaults.format {
                ExportFileFormat::Csv => TextFormat::Csv,
                ExportFileFormat::Tsv => TextFormat::Tsv,
                ExportFileFormat::Json => TextFormat::Json,
                ExportFileFormat::SqlInsert => TextFormat::SqlInsert,
                ExportFileFormat::Markdown => TextFormat::Markdown,
                ExportFileFormat::Html => TextFormat::Html,
                ExportFileFormat::Ndjson => TextFormat::Ndjson,
                ExportFileFormat::Parquet => TextFormat::Parquet,
                ExportFileFormat::ArrowIpc => TextFormat::ArrowIpc,
                ExportFileFormat::Xlsx => TextFormat::Xlsx,
            },
            delimiter: defaults.csv.delimiter.to_string(),
            header: defaults.header,
            null_text: defaults.csv.null_text,
            encoding: match defaults.encoding {
                TextEncoding::Utf8 => TextEncodingItem::Utf8,
                TextEncoding::Utf8Bom => TextEncodingItem::Utf8Bom,
                TextEncoding::Utf16Le => TextEncodingItem::Utf16Le,
                TextEncoding::Windows1252 => TextEncodingItem::Windows1252,
            },
            escape_formulas: defaults.csv.escape_formulas,
            gzip: defaults.gzip,
            names: FileNamePatternItem {
                pattern: defaults.names.pattern,
                timestamp_format: defaults.names.timestamp_format,
            },
            sql: SqlOptionsItem {
                // Checked by the core: at most its MAX_ROWS_PER_INSERT.
                rows_per_insert: u32::try_from(defaults.sql.rows_per_insert).unwrap_or(1),
                omit_schema: defaults.sql.omit_schema,
                keyword_case: match defaults.sql.keyword_case {
                    KeywordCase::Upper => "upper",
                    KeywordCase::Lower => "lower",
                }
                .into(),
                name_case: match defaults.sql.name_case {
                    NameCase::AsIs => "asIs",
                    NameCase::Lower => "lower",
                    NameCase::Upper => "upper",
                }
                .into(),
                upsert: defaults.sql.upsert,
            },
            json: JsonOptionsItem {
                iso_dates: defaults.json.iso_dates,
                json_as_json: defaults.json.json_as_json,
            },
        }
    }
}

impl ExportDefaultsItem {
    /// The defaults as the core reads them; the core checks them before they are saved.
    pub fn into_defaults(self) -> Result<spelaion_core::ExportDefaults, String> {
        use spelaion_core::ExportFileFormat;
        let format = match self.format {
            TextFormat::Csv => ExportFileFormat::Csv,
            TextFormat::Tsv => ExportFileFormat::Tsv,
            TextFormat::Json => ExportFileFormat::Json,
            TextFormat::SqlInsert => ExportFileFormat::SqlInsert,
            TextFormat::Markdown => ExportFileFormat::Markdown,
            TextFormat::Html => ExportFileFormat::Html,
            TextFormat::Ndjson => ExportFileFormat::Ndjson,
            TextFormat::Parquet => ExportFileFormat::Parquet,
            TextFormat::ArrowIpc => ExportFileFormat::ArrowIpc,
            TextFormat::Xlsx => ExportFileFormat::Xlsx,
            TextFormat::InList => return Err("an IN list is not a file format".into()),
        };
        let mut chars = self.delimiter.chars();
        let (Some(delimiter), None) = (chars.next(), chars.next()) else {
            return Err("the delimiter must be exactly one character".into());
        };
        Ok(spelaion_core::ExportDefaults {
            format,
            header: self.header,
            csv: spelaion_core::CsvOptions {
                delimiter,
                null_text: self.null_text,
                escape_formulas: self.escape_formulas,
            },
            encoding: self.encoding.into(),
            gzip: self.gzip,
            names: self.names.into(),
            sql: self.sql.options()?,
            json: self.json.into(),
        })
    }
}

/// What writing an export file did.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ExportSummaryItem {
    pub rows: f64,
    pub bytes: f64,
    /// Characters the encoding lacks, written as `?`.
    pub replaced: f64,
}

impl From<spelaion_core::FileSummary> for ExportSummaryItem {
    fn from(summary: spelaion_core::FileSummary) -> Self {
        Self {
            rows: summary.rows as f64,
            bytes: summary.bytes as f64,
            replaced: summary.replaced as f64,
        }
    }
}

/// Rows and bytes written so far by a streaming export; `table` is the position of the table
/// being written when several are exported.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ExportProgressItem {
    pub table: Option<u32>,
    pub rows: f64,
    pub bytes: f64,
}

/// How a job ended (ADR-060): the one answer of every command that runs a job of the core (an
/// export, an import, a backup, a restore, a file run, a data search, a column's statistics),
/// read from `spelaion_core::JobEnd`. Generic over what the job returns (`T`) and what it
/// leaves behind when it stops early (`K`: the rows an import committed, the files an export
/// of several tables wrote, the tables a search read, or nothing).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum JobOutcome<T, K> {
    Done {
        result: T,
    },
    /// It stopped at a limit it was given, with what it found until then.
    StoppedAtLimit {
        result: T,
    },
    /// What was already committed or written stays.
    Cancelled {
        kept: K,
    },
    /// What was already committed or written stays.
    Failed {
        message: String,
        kept: K,
    },
    /// The connection's type asks before it runs: ask, then run it again with `confirmed`.
    NeedsConfirmation,
    /// The connection's password must be asked first.
    PasswordRequired,
    /// Only a single read may run there (an export runs the query again).
    NotARead {
        message: String,
    },
}

impl<T, K> JobOutcome<T, K> {
    /// The job's ending, with what it returns and what it kept made into their items.
    pub fn from_end<U, L>(
        end: spelaion_core::JobEnd<U, L>,
        result: impl FnOnce(U) -> T,
        kept: impl FnOnce(L) -> K,
    ) -> Self {
        use spelaion_core::{JobEnd, Refusal};
        match end {
            JobEnd::Done(done) => Self::Done {
                result: result(done),
            },
            JobEnd::StoppedAtLimit(done) => Self::StoppedAtLimit {
                result: result(done),
            },
            JobEnd::Cancelled(left) => Self::Cancelled { kept: kept(left) },
            JobEnd::Failed {
                message,
                kept: left,
            } => Self::Failed {
                message,
                kept: kept(left),
            },
            JobEnd::Refused(Refusal::NeedsConfirmation) => Self::NeedsConfirmation,
            JobEnd::Refused(Refusal::PasswordRequired) => Self::PasswordRequired,
            JobEnd::Refused(Refusal::NotARead(message)) => Self::NotARead { message },
        }
    }
}

impl<T> JobOutcome<T, ()> {
    /// A job that failed before the core ran it (its session could not be opened).
    pub fn failed(message: String) -> Self {
        Self::Failed { message, kept: () }
    }
}

/// How a streaming export ended.
pub type ExportOutcome = JobOutcome<ExportSummaryItem, ()>;

impl From<Result<spelaion_core::FileSummary, spelaion_core::ExportError>> for ExportOutcome {
    fn from(result: Result<spelaion_core::FileSummary, spelaion_core::ExportError>) -> Self {
        Self::from_end(result.into(), ExportSummaryItem::from, |()| ())
    }
}

/// A table data tab's view to export: every row its filter keeps, in its order.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TableExportItem {
    pub schema: String,
    pub name: String,
    pub filter: String,
    pub order_by: String,
}

/// A table or view chosen in the explorer.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RelationRefItem {
    pub schema: String,
    pub name: String,
}

/// A file written by `export_tables`.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ExportedFileItem {
    pub schema: String,
    pub name: String,
    pub path: String,
    pub summary: ExportSummaryItem,
}

impl From<spelaion_core::ExportedFile> for ExportedFileItem {
    fn from(f: spelaion_core::ExportedFile) -> Self {
        Self {
            schema: f.schema,
            name: f.name,
            path: f.path.display().to_string(),
            summary: f.summary.into(),
        }
    }
}

/// Where exporting several tables stopped: the files finished before, which stay, and the
/// position of the table it stopped at.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TablesStoppedItem {
    pub files: Vec<ExportedFileItem>,
    pub table: u32,
}

impl From<spelaion_core::TablesStopped> for TablesStoppedItem {
    fn from(stopped: spelaion_core::TablesStopped) -> Self {
        Self {
            files: stopped.files.into_iter().map(Into::into).collect(),
            table: u32::try_from(stopped.table).unwrap_or(u32::MAX),
        }
    }
}

/// How exporting several tables ended: the files written, and where it stopped if it did.
pub type ExportTablesOutcome = JobOutcome<Vec<ExportedFileItem>, TablesStoppedItem>;

/// What the export dialog says before running a query again (see `spelaion_core::RerunCheck`).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RerunCheckItem {
    pub refused: Option<String>,
    pub open_transaction: bool,
}

// ------------------------------------------------- SQL files and open tabs (ADR-036)

/// The encoding a `.sql` file was read in and is written back in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum FileEncodingItem {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Windows1252,
}

impl From<spelaion_core::FileEncoding> for FileEncodingItem {
    fn from(e: spelaion_core::FileEncoding) -> Self {
        match e {
            spelaion_core::FileEncoding::Utf8 => Self::Utf8,
            spelaion_core::FileEncoding::Utf8Bom => Self::Utf8Bom,
            spelaion_core::FileEncoding::Utf16Le => Self::Utf16Le,
            spelaion_core::FileEncoding::Utf16Be => Self::Utf16Be,
            spelaion_core::FileEncoding::Windows1252 => Self::Windows1252,
        }
    }
}

impl From<FileEncodingItem> for spelaion_core::FileEncoding {
    fn from(e: FileEncodingItem) -> Self {
        match e {
            FileEncodingItem::Utf8 => Self::Utf8,
            FileEncodingItem::Utf8Bom => Self::Utf8Bom,
            FileEncodingItem::Utf16Le => Self::Utf16Le,
            FileEncodingItem::Utf16Be => Self::Utf16Be,
            FileEncodingItem::Windows1252 => Self::Windows1252,
        }
    }
}

/// The line break a `.sql` file is written with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum LineEndingItem {
    Lf,
    CrLf,
    Cr,
}

impl From<spelaion_core::LineEnding> for LineEndingItem {
    fn from(e: spelaion_core::LineEnding) -> Self {
        match e {
            spelaion_core::LineEnding::Lf => Self::Lf,
            spelaion_core::LineEnding::CrLf => Self::CrLf,
            spelaion_core::LineEnding::Cr => Self::Cr,
        }
    }
}

impl From<LineEndingItem> for spelaion_core::LineEnding {
    fn from(e: LineEndingItem) -> Self {
        match e {
            LineEndingItem::Lf => Self::Lf,
            LineEndingItem::CrLf => Self::CrLf,
            LineEndingItem::Cr => Self::Cr,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FileFormatItem {
    pub encoding: FileEncodingItem,
    pub line_ending: LineEndingItem,
}

impl From<spelaion_core::FileFormat> for FileFormatItem {
    fn from(f: spelaion_core::FileFormat) -> Self {
        Self {
            encoding: f.encoding.into(),
            line_ending: f.line_ending.into(),
        }
    }
}

impl From<FileFormatItem> for spelaion_core::FileFormat {
    fn from(f: FileFormatItem) -> Self {
        Self {
            encoding: f.encoding.into(),
            line_ending: f.line_ending.into(),
        }
    }
}

/// A `.sql` file read by the core: its text with `\n` line breaks.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SqlFileItem {
    pub path: String,
    /// The file's name, for the tab's title.
    pub name: String,
    pub text: String,
    pub format: FileFormatItem,
    /// SHA-256 of the file's bytes, sent back with the next save.
    pub hash: String,
}

/// What a save did. The conflicts are answers, not errors: the app asks the user.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SaveFileOutcome {
    #[serde(rename_all = "camelCase")]
    Saved {
        path: String,
        name: String,
        hash: String,
        format: FileFormatItem,
    },
    /// The file changed on disk since it was read or saved: overwrite, reload or cancel.
    ChangedOnDisk,
    /// The file was deleted on disk since: write it again or cancel.
    DeletedOnDisk,
    /// The file's encoding cannot hold this character: save as UTF-8 instead?
    Unrepresentable { character: String, encoding: String },
}

/// The file behind a kept file tab.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenTabFileItem {
    pub path: String,
    pub hash: Option<String>,
    pub format: FileFormatItem,
    /// The text differs from the file: it is restored as unsaved.
    pub modified: bool,
}

/// An editor tab as kept between runs: text and settings, never results or session state.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenTabItem {
    pub title: Option<String>,
    pub text: String,
    pub connection: Option<String>,
    /// The other database of its connection it was on (ADR-074, SDB-505); `None` for its own.
    pub database: Option<String>,
    /// The folder of its connection, as the page holds it (ADR-075; none for a personal
    /// connection or none): the core keeps the tab under it (`tab_scope`).
    #[serde(default)]
    pub folder: Option<String>,
    pub pinned: bool,
    pub on_error: Option<OnErrorItem>,
    pub timeout_seconds: Option<u32>,
    pub snippet_name: Option<String>,
    pub file: Option<OpenTabFileItem>,
    /// A notebook tab (ADR-087): `text` is the notebook's document as its file holds it.
    #[serde(default)]
    pub notebook: bool,
}

impl From<OpenTabItem> for spelaion_core::SavedTab {
    fn from(t: OpenTabItem) -> Self {
        Self {
            title: t.title,
            text: t.text,
            connection: t.connection,
            database: t.database.filter(|d| !d.is_empty()),
            pinned: t.pinned,
            on_error: t.on_error.map(Into::into),
            timeout_seconds: t.timeout_seconds,
            snippet_name: t.snippet_name,
            file: t.file.map(|f| spelaion_core::SavedFile {
                path: f.path,
                hash: f.hash,
                encoding: f.format.encoding.into(),
                line_ending: f.format.line_ending.into(),
                modified: f.modified,
            }),
            // Its place in the window is the core's to give (`window_sets`).
            window_position: None,
            notebook: t.notebook,
        }
    }
}

impl From<spelaion_core::SavedTab> for OpenTabItem {
    fn from(t: spelaion_core::SavedTab) -> Self {
        Self {
            title: t.title,
            text: t.text,
            connection: t.connection,
            database: t.database,
            folder: None,
            pinned: t.pinned,
            on_error: t.on_error.map(Into::into),
            timeout_seconds: t.timeout_seconds,
            snippet_name: t.snippet_name,
            file: t.file.map(|f| OpenTabFileItem {
                path: f.path,
                hash: f.hash,
                format: FileFormatItem {
                    encoding: f.encoding.into(),
                    line_ending: f.line_ending.into(),
                },
                modified: f.modified,
            }),
            notebook: t.notebook,
        }
    }
}

/// Why a restored tab is not exactly as it was kept.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RestoreNoteItem {
    ConnectionMissing {
        connection: String,
    },
    /// Its connection no longer opens the database it was on (ADR-074): it is on its own now.
    DatabaseMissing {
        database: String,
    },
    FileMissing,
    FileNoAnswer,
    FileUnreadable {
        message: String,
    },
    FileChangedOnDisk,
}

impl From<spelaion_core::RestoreNote> for RestoreNoteItem {
    fn from(n: spelaion_core::RestoreNote) -> Self {
        match n {
            spelaion_core::RestoreNote::ConnectionMissing { connection } => {
                Self::ConnectionMissing { connection }
            }
            spelaion_core::RestoreNote::DatabaseMissing { database } => {
                Self::DatabaseMissing { database }
            }
            spelaion_core::RestoreNote::FileMissing => Self::FileMissing,
            spelaion_core::RestoreNote::FileNoAnswer => Self::FileNoAnswer,
            spelaion_core::RestoreNote::FileUnreadable { message } => {
                Self::FileUnreadable { message }
            }
            spelaion_core::RestoreNote::FileChangedOnDisk => Self::FileChangedOnDisk,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RestoredTabItem {
    pub tab: OpenTabItem,
    pub notes: Vec<RestoreNoteItem>,
    /// Its place in the window when it was kept, if it was kept with one: a folder opened
    /// again puts its tabs back there among the tabs on screen.
    #[serde(default)]
    pub position: Option<u32>,
}

/// The kept tabs of the window and of every open folder (ADR-075), checked by the core and in
/// the window's order. They come back disconnected.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RestoredTabsItem {
    pub tabs: Vec<RestoredTabItem>,
    pub active: Option<u32>,
    /// The personal "reconnect at startup" setting: connect only, never run.
    pub reconnect: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RecentFileItem {
    pub path: String,
    pub name: String,
    /// Still on disk (checked when listed).
    pub exists: bool,
}

/// A connection the user used recently (SDB-603), as the core keeps it: its identity and when
/// the app last opened a session on it. Nothing else: the page shows the connection as the
/// explorer lists it now, and leaves out one it no longer lists (deleted, or its folder closed
/// or not trusted).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RecentConnectionItem {
    pub connection: ConnectionKeyItem,
    /// Milliseconds since the Unix epoch.
    #[specta(type = specta_typescript::Number)]
    pub used_ms: i64,
}

/// The numbers about a grid selection (the calc panel), computed by the core over the stored
/// result. Values are text as the grid shows them; counts are exact up to 2^53.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SelectionStatsItem {
    pub cells: f64,
    pub nulls: f64,
    /// Cells that are not NULL.
    pub values: f64,
    pub distinct: f64,
    /// More different values than the core counts: `distinct` reads "N+".
    pub distinct_capped: bool,
    /// Numeric values: what sum, average and median take.
    pub numbers: f64,
    pub sum: Option<String>,
    pub avg: Option<String>,
    pub median: Option<String>,
    /// Too many numbers for a median.
    pub median_capped: bool,
    /// `None` when the selection mixes values that do not compare (numbers and text).
    pub min: Option<String>,
    pub max: Option<String>,
    /// The most frequent value, when one repeats.
    pub mode: Option<String>,
    pub mode_count: f64,
}

impl From<spelaion_core::SelectionStats> for SelectionStatsItem {
    fn from(s: spelaion_core::SelectionStats) -> Self {
        Self {
            cells: s.cells as f64,
            nulls: s.nulls as f64,
            values: s.values as f64,
            distinct: s.distinct as f64,
            distinct_capped: s.distinct_capped,
            numbers: s.numbers as f64,
            sum: s.sum,
            avg: s.avg,
            median: s.median,
            median_capped: s.median_capped,
            min: s.min,
            max: s.max,
            mode: s.mode,
            mode_count: s.mode_count as f64,
        }
    }
}

/// A column of a table data tab, for its statistics: the tab's table and filter.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ColumnStatsTarget {
    pub schema: String,
    pub name: String,
    pub filter: String,
}

/// Whether a statistic could be computed.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum StatStateItem {
    Done,
    /// The column's type has no such number (booleans have no minimum).
    NotForType,
    /// The engine refused it: its message.
    Failed {
        message: String,
    },
}

impl<T> From<&spelaion_core::Stat<T>> for StatStateItem {
    fn from(stat: &spelaion_core::Stat<T>) -> Self {
        match stat {
            spelaion_core::Stat::Value(_) => Self::Done,
            spelaion_core::Stat::NotForType => Self::NotForType,
            spelaion_core::Stat::Failed(message) => Self::Failed {
                message: message.clone(),
            },
        }
    }
}

/// One of a column's most frequent values.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TopValueItem {
    /// `None` for NULL.
    pub text: Option<String>,
    pub count: f64,
    /// The condition the core wrote to keep these rows (added to the tab's filter with
    /// `add_table_condition`); `None` when the value is too long to filter by.
    pub condition: Option<String>,
}

/// A table column's statistics, counted by the server with read-only queries.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ColumnStatsItem {
    /// Rows the numbers describe (`sampleRows` when sampled).
    pub rows: f64,
    pub sampled: bool,
    pub sample_rows: f64,
    pub nulls: f64,
    pub distinct: Option<f64>,
    pub distinct_state: StatStateItem,
    pub min: Option<String>,
    pub max: Option<String>,
    pub range_state: StatStateItem,
    pub top: Vec<TopValueItem>,
    pub top_state: StatStateItem,
    /// The statements that ran, every one a read.
    pub statements: Vec<String>,
    /// The column is masked (ADR-051): minimum, maximum and frequent values are the mask.
    pub masked: bool,
}

impl ColumnStatsItem {
    pub fn new(s: spelaion_core::ColumnStats, sample_rows: u64) -> Self {
        let distinct_state = StatStateItem::from(&s.distinct);
        let range_state = StatStateItem::from(&s.range);
        let top_state = StatStateItem::from(&s.top);
        let (min, max) = match s.range {
            spelaion_core::Stat::Value(range) => range,
            spelaion_core::Stat::NotForType | spelaion_core::Stat::Failed(_) => (None, None),
        };
        Self {
            rows: s.rows as f64,
            sampled: s.sampled,
            sample_rows: sample_rows as f64,
            nulls: s.nulls as f64,
            distinct: match s.distinct {
                spelaion_core::Stat::Value(n) => Some(n as f64),
                spelaion_core::Stat::NotForType | spelaion_core::Stat::Failed(_) => None,
            },
            distinct_state,
            min,
            max,
            range_state,
            top: match s.top {
                spelaion_core::Stat::Value(top) => top
                    .into_iter()
                    .map(|v| TopValueItem {
                        text: v.text,
                        count: v.count as f64,
                        condition: v.condition,
                    })
                    .collect(),
                spelaion_core::Stat::NotForType | spelaion_core::Stat::Failed(_) => Vec::new(),
            },
            top_state,
            statements: s.statements,
            masked: s.masked,
        }
    }
}

/// How asking for a column's statistics ended.
pub type ColumnStatsOutcome = JobOutcome<Box<ColumnStatsItem>, ()>;

/// The kind of chart drawn from a result (ADR-040).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChartKindItem {
    Bar,
    Line,
    Pie,
}

impl From<ChartKindItem> for spelaion_core::ChartKind {
    fn from(kind: ChartKindItem) -> Self {
        match kind {
            ChartKindItem::Bar => Self::Bar,
            ChartKindItem::Line => Self::Line,
            ChartKindItem::Pie => Self::Pie,
        }
    }
}

/// How the rows that share a point are combined.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChartAggregateItem {
    Sum,
    Avg,
    Min,
    Max,
    Count,
}

impl From<ChartAggregateItem> for spelaion_core::ChartAggregate {
    fn from(aggregate: ChartAggregateItem) -> Self {
        match aggregate {
            ChartAggregateItem::Sum => Self::Sum,
            ChartAggregateItem::Avg => Self::Avg,
            ChartAggregateItem::Min => Self::Min,
            ChartAggregateItem::Max => Self::Max,
            ChartAggregateItem::Count => Self::Count,
        }
    }
}

/// What to draw: columns by position in the result, never values.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChartRequestItem {
    pub kind: ChartKindItem,
    pub x: u32,
    pub y: Vec<u32>,
    pub aggregate: ChartAggregateItem,
}

impl From<ChartRequestItem> for spelaion_core::ChartRequest {
    fn from(r: ChartRequestItem) -> Self {
        Self {
            kind: r.kind.into(),
            x: r.x as usize,
            y: r.y.into_iter().map(|c| c as usize).collect(),
            aggregate: r.aggregate.into(),
        }
    }
}

/// A point's label: the X value as the grid shows it, NULL, or the rows combined in "Other".
#[derive(Debug, Clone, Serialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ChartLabelItem {
    Value { text: String },
    Null,
    Other,
}

/// One Y column: a value per point (`null`: no row of that point had a number).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChartSeriesItem {
    pub column: u32,
    pub name: String,
    pub values: Vec<Option<f64>>,
}

/// How the rows became points.
#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ChartReductionItem {
    Rows,
    Grouped,
    Ranges,
    Other,
}

/// The points of a chart, prepared by the core from the stored result: at most
/// `MAX_CHART_POINTS` labels and a value per label and series. It never carries rows.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChartPointsItem {
    pub labels: Vec<ChartLabelItem>,
    /// Where each point sits on a continuous X axis, for lines.
    pub positions: Option<Vec<f64>>,
    pub series: Vec<ChartSeriesItem>,
    pub reduction: ChartReductionItem,
    /// Rows of the current view that were read.
    pub rows: u32,
    /// Different X values; a lower bound when `groups_capped`.
    pub groups: u32,
    pub groups_capped: bool,
    /// Rows left out: their X is NULL or infinite on a continuous axis.
    pub skipped_rows: u32,
    /// Y cells that are NULL or not a number.
    pub empty_values: u32,
    /// Pie values with no slice (zero, negative or empty).
    pub hidden_slices: u32,
}

impl From<spelaion_core::ChartData> for ChartPointsItem {
    fn from(d: spelaion_core::ChartData) -> Self {
        Self {
            labels: d
                .labels
                .into_iter()
                .map(|label| match label {
                    spelaion_core::ChartLabel::Value(text) => ChartLabelItem::Value { text },
                    spelaion_core::ChartLabel::Null => ChartLabelItem::Null,
                    spelaion_core::ChartLabel::Other => ChartLabelItem::Other,
                })
                .collect(),
            positions: d.positions,
            series: d
                .series
                .into_iter()
                .map(|s| ChartSeriesItem {
                    column: s.column as u32,
                    name: s.name,
                    values: s.values,
                })
                .collect(),
            reduction: match d.reduction {
                spelaion_core::ChartReduction::Rows => ChartReductionItem::Rows,
                spelaion_core::ChartReduction::Grouped => ChartReductionItem::Grouped,
                spelaion_core::ChartReduction::Ranges => ChartReductionItem::Ranges,
                spelaion_core::ChartReduction::Other => ChartReductionItem::Other,
            },
            rows: saturating_u32(d.rows),
            groups: saturating_u32(d.groups),
            groups_capped: d.groups_capped,
            skipped_rows: saturating_u32(d.skipped_rows),
            empty_values: saturating_u32(d.empty_values),
            hidden_slices: saturating_u32(d.hidden_slices),
        }
    }
}

/// A count for the UI (counts of a stored result fit; a larger one reads as the largest).
fn saturating_u32(n: u64) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The format of a chart image saved to a file.
#[derive(Debug, Clone, Copy, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ChartImageFormatItem {
    Png,
    Svg,
}

impl From<ChartImageFormatItem> for spelaion_core::ChartImageFormat {
    fn from(format: ChartImageFormatItem) -> Self {
        match format {
            ChartImageFormatItem::Png => Self::Png,
            ChartImageFormatItem::Svg => Self::Svg,
        }
    }
}

/// A column of a schema's relation: the catalog metadata search keeps (ADR-043).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SchemaColumnItem {
    pub table: String,
    pub name: String,
    pub native_type: String,
}

impl From<spelaion_driver_api::SchemaColumn> for SchemaColumnItem {
    fn from(c: spelaion_driver_api::SchemaColumn) -> Self {
        Self {
            table: c.table,
            name: c.name,
            native_type: c.native_type,
        }
    }
}

/// A table or view a data search reads.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SearchTableItem {
    pub schema: String,
    pub table: String,
}

/// What to search for and where (ADR-043): the value is bound as a parameter by the core.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DataSearchRequestItem {
    pub value: String,
    pub tables: Vec<SearchTableItem>,
    pub case_sensitive: bool,
    pub numbers: bool,
    pub large: bool,
    pub rows_per_table: u32,
}

impl From<DataSearchRequestItem> for spelaion_core::DataSearchRequest {
    fn from(r: DataSearchRequestItem) -> Self {
        Self {
            value: r.value,
            tables: r
                .tables
                .into_iter()
                .map(|t| spelaion_core::SearchTable {
                    schema: t.schema,
                    table: t.table,
                })
                .collect(),
            options: spelaion_core::DataSearchOptions {
                case_sensitive: r.case_sensitive,
                numbers: r.numbers,
                large: r.large,
                rows_per_table: r.rows_per_table,
            },
        }
    }
}

/// The data search's limits, for the form.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DataSearchLimitsItem {
    pub max_tables: u32,
    pub max_rows_per_table: u32,
    pub default_rows_per_table: u32,
    pub max_hits: u32,
    pub max_value_chars: u32,
}

/// One searched column of a hit that matched.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ColumnMatchItem {
    pub column: String,
    /// Its text around the match; `None` for binary columns.
    pub text: Option<String>,
}

/// A primary key column of a hit and its value as text.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct KeyPartItem {
    pub column: String,
    pub value: String,
}

/// A row that contains the value.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SearchHitItem {
    pub key: Vec<KeyPartItem>,
    pub matches: Vec<ColumnMatchItem>,
    /// The filter of the table data tab that shows this row, written by the core.
    pub filter: Option<String>,
}

/// How searching one table ended.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TableStatusItem {
    Searched {
        columns: u32,
        hits: Vec<SearchHitItem>,
        more: bool,
    },
    NoColumns,
    /// Left out on purpose, and why (ADR-091: only a server's own base tables are read there).
    NotSearched {
        reason: String,
    },
    Failed {
        message: String,
    },
    Cancelled,
}

/// What a data search tells while it runs.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum DataSearchEventItem {
    Started {
        index: u32,
        total: u32,
        schema: String,
        table: String,
    },
    Finished {
        schema: String,
        table: String,
        status: TableStatusItem,
    },
}

impl From<spelaion_core::DataSearchEvent> for DataSearchEventItem {
    fn from(event: spelaion_core::DataSearchEvent) -> Self {
        match event {
            spelaion_core::DataSearchEvent::Started {
                index,
                total,
                schema,
                table,
            } => Self::Started {
                index: u32::try_from(index).unwrap_or(u32::MAX),
                total: u32::try_from(total).unwrap_or(u32::MAX),
                schema,
                table,
            },
            spelaion_core::DataSearchEvent::Finished(outcome) => Self::Finished {
                schema: outcome.schema,
                table: outcome.table,
                status: match outcome.status {
                    spelaion_core::TableStatus::Searched {
                        columns,
                        hits,
                        more,
                    } => TableStatusItem::Searched {
                        columns,
                        more,
                        hits: hits
                            .into_iter()
                            .map(|h| SearchHitItem {
                                key: h
                                    .key
                                    .into_iter()
                                    .map(|(column, value)| KeyPartItem { column, value })
                                    .collect(),
                                matches: h
                                    .matches
                                    .into_iter()
                                    .map(|m| ColumnMatchItem {
                                        column: m.column,
                                        text: m.text,
                                    })
                                    .collect(),
                                filter: h.filter,
                            })
                            .collect(),
                    },
                    spelaion_core::TableStatus::NoColumns => TableStatusItem::NoColumns,
                    spelaion_core::TableStatus::NotSearched(reason) => {
                        TableStatusItem::NotSearched { reason }
                    }
                    spelaion_core::TableStatus::Failed(message) => {
                        TableStatusItem::Failed { message }
                    }
                    spelaion_core::TableStatus::Cancelled => TableStatusItem::Cancelled,
                },
            },
        }
    }
}

/// What a data search read: the tables it read to the end and the hits it found. How it ended
/// (done, cancelled, or stopped at the most hits a search returns) is its [`DataSearchOutcome`].
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DataSearchSummaryItem {
    pub tables: u32,
    pub hits: u32,
}

impl From<spelaion_core::DataSearchSummary> for DataSearchSummaryItem {
    fn from(s: spelaion_core::DataSearchSummary) -> Self {
        Self {
            tables: u32::try_from(s.tables).unwrap_or(u32::MAX),
            hits: u32::try_from(s.hits).unwrap_or(u32::MAX),
        }
    }
}

/// How a data search ended: whichever way, with what it read.
pub type DataSearchOutcome = JobOutcome<DataSearchSummaryItem, DataSearchSummaryItem>;

/// What a cell panel's value picker writes (SDB-58): a date and time, one of the allowed values,
/// or a row of the table a foreign key references. Exactly the field its `kind` names is set.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ValuePickerItem {
    pub kind: ValuePickerKind,
    pub temporal: Option<TemporalPickerItem>,
    pub choice: Option<ChoicePickerItem>,
    pub key: Option<KeyPickerItem>,
}

#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ValuePickerKind {
    Temporal,
    Choice,
    ForeignKey,
}

impl From<spelaion_core::ValuePicker> for ValuePickerItem {
    fn from(picker: spelaion_core::ValuePicker) -> Self {
        let empty = |kind| Self {
            kind,
            temporal: None,
            choice: None,
            key: None,
        };
        match picker {
            spelaion_core::ValuePicker::Temporal(t) => Self {
                temporal: Some(t.into()),
                ..empty(ValuePickerKind::Temporal)
            },
            spelaion_core::ValuePicker::Choice(c) => Self {
                choice: Some(c.into()),
                ..empty(ValuePickerKind::Choice)
            },
            spelaion_core::ValuePicker::ForeignKey(k) => Self {
                key: Some(KeyPickerItem {
                    name: k.name,
                    schema: k.schema,
                    table: k.table,
                    columns: k.columns,
                    referenced_columns: k.referenced_columns,
                }),
                ..empty(ValuePickerKind::ForeignKey)
            },
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum TemporalKindItem {
    Date,
    Time,
    Timestamp,
    /// Written in UTC with `+00`, as the grid shows it.
    TimestampTz,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum TemporalStepItem {
    Fraction,
    /// SQL Server's `datetime`: thousandths ending in 0, 3 or 7.
    SqlServerDatetime,
    /// Whole minutes (SQL Server's `smalldatetime`).
    Minutes,
}

/// A date and time picker: what it writes and how precisely.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TemporalPickerItem {
    pub kind: TemporalKindItem,
    /// Fractional digits of a second the column keeps (0 to 7).
    pub digits: u8,
    pub padded: bool,
    pub step: TemporalStepItem,
    /// A time zone is written with its own offset (SQL Server's `datetimeoffset`), not in UTC.
    pub keeps_offset: bool,
}

impl From<spelaion_core::TemporalPicker> for TemporalPickerItem {
    fn from(t: spelaion_core::TemporalPicker) -> Self {
        use spelaion_core::{TemporalKind, TemporalStep};
        Self {
            kind: match t.kind {
                TemporalKind::Date => TemporalKindItem::Date,
                TemporalKind::Time => TemporalKindItem::Time,
                TemporalKind::Timestamp => TemporalKindItem::Timestamp,
                TemporalKind::TimestampTz => TemporalKindItem::TimestampTz,
            },
            digits: t.digits,
            padded: t.padded,
            step: match t.step {
                TemporalStep::Fraction => TemporalStepItem::Fraction,
                TemporalStep::SqlServerDatetime => TemporalStepItem::SqlServerDatetime,
                TemporalStep::Minutes => TemporalStepItem::Minutes,
            },
            keeps_offset: t.keeps_offset,
        }
    }
}

impl From<TemporalPickerItem> for spelaion_core::TemporalPicker {
    fn from(t: TemporalPickerItem) -> Self {
        use spelaion_core::{TemporalKind, TemporalStep};
        Self {
            kind: match t.kind {
                TemporalKindItem::Date => TemporalKind::Date,
                TemporalKindItem::Time => TemporalKind::Time,
                TemporalKindItem::Timestamp => TemporalKind::Timestamp,
                TemporalKindItem::TimestampTz => TemporalKind::TimestampTz,
            },
            digits: t.digits,
            padded: t.padded,
            step: match t.step {
                TemporalStepItem::Fraction => TemporalStep::Fraction,
                TemporalStepItem::SqlServerDatetime => TemporalStep::SqlServerDatetime,
                TemporalStepItem::Minutes => TemporalStep::Minutes,
            },
            keeps_offset: t.keeps_offset,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ChoiceSourceItem {
    Enum,
    Set,
    Check,
}

/// A column's allowed values, in the catalog's order.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChoicePickerItem {
    pub source: ChoiceSourceItem,
    pub values: Vec<String>,
}

impl From<spelaion_core::ChoicePicker> for ChoicePickerItem {
    fn from(c: spelaion_core::ChoicePicker) -> Self {
        use spelaion_core::ChoiceSource;
        Self {
            source: match c.source {
                ChoiceSource::Enum => ChoiceSourceItem::Enum,
                ChoiceSource::Set => ChoiceSourceItem::Set,
                ChoiceSource::Check => ChoiceSourceItem::Check,
            },
            values: c.values,
        }
    }
}

impl From<ChoicePickerItem> for spelaion_core::ChoicePicker {
    fn from(c: ChoicePickerItem) -> Self {
        use spelaion_core::ChoiceSource;
        Self {
            source: match c.source {
                ChoiceSourceItem::Enum => ChoiceSource::Enum,
                ChoiceSourceItem::Set => ChoiceSource::Set,
                ChoiceSourceItem::Check => ChoiceSource::Check,
            },
            values: c.values,
        }
    }
}

/// The foreign key a column belongs to.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct KeyPickerItem {
    pub name: String,
    pub schema: String,
    pub table: String,
    /// This table's columns, in the key's order.
    pub columns: Vec<String>,
    /// The referenced table's columns, in the same order.
    pub referenced_columns: Vec<String>,
}

/// A date and time as picked in the date and time picker.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PickedTimeItem {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// Fractional digits of the second, as typed.
    pub fraction: String,
    /// Minutes east of UTC the time was picked in.
    pub offset_minutes: i32,
}

impl From<PickedTimeItem> for spelaion_core::PickedTime {
    fn from(p: PickedTimeItem) -> Self {
        Self {
            year: p.year,
            month: p.month,
            day: p.day,
            hour: p.hour,
            minute: p.minute,
            second: p.second,
            fraction: p.fraction,
            offset_minutes: p.offset_minutes,
        }
    }
}

/// A page of the foreign key picker's search of the referenced table.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ReferencedRowsItem {
    /// The referenced key's columns first, then a few text columns.
    pub columns: Vec<String>,
    pub key_columns: u32,
    pub rows: Vec<Vec<Option<String>>>,
    pub offset: u32,
    pub has_more: bool,
    /// Rows a page holds.
    pub page_rows: u32,
}

impl From<spelaion_core::ReferencedRows> for ReferencedRowsItem {
    fn from(r: spelaion_core::ReferencedRows) -> Self {
        Self {
            columns: r.columns,
            key_columns: u32::try_from(r.key_columns).unwrap_or(u32::MAX),
            rows: r.rows,
            offset: u32::try_from(r.offset).unwrap_or(u32::MAX),
            has_more: r.has_more,
            page_rows: u32::try_from(spelaion_core::KEY_PAGE_ROWS).unwrap_or(u32::MAX),
        }
    }
}

/// An account's kind (ADR-048): PostgreSQL roles, MySQL and MariaDB users and roles, SQL Server
/// logins, users and roles.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PrincipalKindItem {
    Role,
    User,
    Login,
}

impl From<PrincipalKindItem> for spelaion_core::PrincipalKind {
    fn from(kind: PrincipalKindItem) -> Self {
        match kind {
            PrincipalKindItem::Role => Self::Role,
            PrincipalKindItem::User => Self::User,
            PrincipalKindItem::Login => Self::Login,
        }
    }
}

impl From<spelaion_core::PrincipalKind> for PrincipalKindItem {
    fn from(kind: spelaion_core::PrincipalKind) -> Self {
        match kind {
            spelaion_core::PrincipalKind::Role => Self::Role,
            spelaion_core::PrincipalKind::User => Self::User,
            spelaion_core::PrincipalKind::Login => Self::Login,
        }
    }
}

/// An account as the explorer lists it (a MySQL user as `'name'@'host'`).
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PrincipalTargetItem {
    pub kind: PrincipalKindItem,
    pub name: String,
}

impl From<PrincipalTargetItem> for spelaion_core::PrincipalTarget {
    fn from(item: PrincipalTargetItem) -> Self {
        Self {
            kind: item.kind.into(),
            name: item.name,
        }
    }
}

/// A new account. Its password is never part of it: only whether one is set (ADR-048).
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct NewPrincipalItem {
    pub kind: PrincipalKindItem,
    pub name: String,
    pub host: String,
    pub with_password: bool,
    pub can_login: bool,
    pub superuser: bool,
    pub create_db: bool,
    pub create_role: bool,
    pub default_database: String,
    pub check_policy: bool,
    pub login: String,
    pub default_schema: String,
}

/// What to do with an account (ADR-048).
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PrincipalChangeItem {
    Create { account: NewPrincipalItem },
    SetPassword { target: PrincipalTargetItem },
    Lock { target: PrincipalTargetItem },
    Unlock { target: PrincipalTargetItem },
    Drop { target: PrincipalTargetItem },
}

impl From<PrincipalChangeItem> for spelaion_core::PrincipalChange {
    fn from(item: PrincipalChangeItem) -> Self {
        match item {
            PrincipalChangeItem::Create { account } => Self::Create(spelaion_core::NewPrincipal {
                kind: Some(account.kind.into()),
                name: account.name,
                host: account.host,
                with_password: account.with_password,
                can_login: account.can_login,
                superuser: account.superuser,
                create_db: account.create_db,
                create_role: account.create_role,
                default_database: account.default_database,
                check_policy: account.check_policy,
                login: account.login,
                default_schema: account.default_schema,
            }),
            PrincipalChangeItem::SetPassword { target } => Self::SetPassword(target.into()),
            PrincipalChangeItem::Lock { target } => Self::Lock(target.into()),
            PrincipalChangeItem::Unlock { target } => Self::Unlock(target.into()),
            PrincipalChangeItem::Drop { target } => Self::Drop(target.into()),
        }
    }
}

/// Which kinds of account each action has on the session's engine: the core decides.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PrincipalActionsItem {
    pub create: Vec<PrincipalKindItem>,
    pub password: Vec<PrincipalKindItem>,
    pub lock: Vec<PrincipalKindItem>,
    pub drop: Vec<PrincipalKindItem>,
    pub privileges: Vec<PrincipalKindItem>,
}

impl From<spelaion_core::PrincipalActions> for PrincipalActionsItem {
    fn from(actions: spelaion_core::PrincipalActions) -> Self {
        let kinds = |kinds: Vec<spelaion_core::PrincipalKind>| {
            kinds.into_iter().map(PrincipalKindItem::from).collect()
        };
        Self {
            create: kinds(actions.create),
            password: kinds(actions.password),
            lock: kinds(actions.lock),
            drop: kinds(actions.drop),
            privileges: kinds(actions.privileges),
        }
    }
}

/// What a privilege is on (ADR-048).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PrivilegeScopeItem {
    Global,
    Database,
    Schema,
    AllTablesInSchema,
    Table,
    Column,
    Sequence,
    Function,
    Procedure,
    DefaultTables,
    DefaultSequences,
    DefaultFunctions,
    DefaultTypes,
    Role,
}

impl From<PrivilegeScopeItem> for spelaion_core::PrivilegeScope {
    fn from(scope: PrivilegeScopeItem) -> Self {
        match scope {
            PrivilegeScopeItem::Global => Self::Global,
            PrivilegeScopeItem::Database => Self::Database,
            PrivilegeScopeItem::Schema => Self::Schema,
            PrivilegeScopeItem::AllTablesInSchema => Self::AllTablesInSchema,
            PrivilegeScopeItem::Table => Self::Table,
            PrivilegeScopeItem::Column => Self::Column,
            PrivilegeScopeItem::Sequence => Self::Sequence,
            PrivilegeScopeItem::Function => Self::Function,
            PrivilegeScopeItem::Procedure => Self::Procedure,
            PrivilegeScopeItem::DefaultTables => Self::DefaultTables,
            PrivilegeScopeItem::DefaultSequences => Self::DefaultSequences,
            PrivilegeScopeItem::DefaultFunctions => Self::DefaultFunctions,
            PrivilegeScopeItem::DefaultTypes => Self::DefaultTypes,
            PrivilegeScopeItem::Role => Self::Role,
        }
    }
}

impl From<spelaion_core::PrivilegeScope> for PrivilegeScopeItem {
    fn from(scope: spelaion_core::PrivilegeScope) -> Self {
        use spelaion_core::PrivilegeScope as S;
        match scope {
            S::Global => Self::Global,
            S::Database => Self::Database,
            S::Schema => Self::Schema,
            S::AllTablesInSchema => Self::AllTablesInSchema,
            S::Table => Self::Table,
            S::Column => Self::Column,
            S::Sequence => Self::Sequence,
            S::Function => Self::Function,
            S::Procedure => Self::Procedure,
            S::DefaultTables => Self::DefaultTables,
            S::DefaultSequences => Self::DefaultSequences,
            S::DefaultFunctions => Self::DefaultFunctions,
            S::DefaultTypes => Self::DefaultTypes,
            S::Role => Self::Role,
        }
    }
}

/// A scope the form offers for an account, with the names it asks and its privileges.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PrivilegeScopeInfoItem {
    pub scope: PrivilegeScopeItem,
    pub needs_database: bool,
    pub needs_schema: bool,
    pub needs_name: bool,
    /// The schema may be left empty (PostgreSQL's default privileges: every schema).
    pub schema_optional: bool,
    /// The name may be left empty (default privileges: the session's own role).
    pub name_optional: bool,
    /// A column privilege: the form asks for its columns.
    pub needs_columns: bool,
    pub privileges: Vec<String>,
}

/// Where a privilege applies.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PrivilegeTargetItem {
    pub scope: PrivilegeScopeItem,
    pub database: String,
    pub schema: String,
    /// An object's or role's name; default privileges: the role whose new objects get them.
    pub name: String,
    /// A column privilege's columns.
    pub columns: Vec<String>,
}

impl From<PrivilegeTargetItem> for spelaion_core::PrivilegeTarget {
    fn from(item: PrivilegeTargetItem) -> Self {
        Self {
            scope: Some(item.scope.into()),
            database: item.database,
            schema: item.schema,
            name: item.name,
            columns: item.columns,
        }
    }
}

/// Grant or revoke privileges of one scope to an account (ADR-048).
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PrivilegeChangeItem {
    pub grantee: PrincipalTargetItem,
    pub target: PrivilegeTargetItem,
    pub privileges: Vec<String>,
    pub revoke: bool,
    pub grant_option: bool,
}

impl From<PrivilegeChangeItem> for spelaion_core::PrivilegeChange {
    fn from(item: PrivilegeChangeItem) -> Self {
        Self {
            grantee: item.grantee.into(),
            target: item.target.into(),
            privileges: item.privileges,
            revoke: item.revoke,
            grant_option: item.grant_option,
        }
    }
}

/// A privilege an account has, as the catalog says.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct GrantedPrivilegeItem {
    pub target: PrivilegeTargetItem,
    pub privilege: String,
    pub grantable: bool,
    pub denied: bool,
}

impl GrantedPrivilegeItem {
    pub fn from_core(granted: spelaion_core::GrantedPrivilege) -> Option<Self> {
        Some(Self {
            target: PrivilegeTargetItem {
                scope: granted.target.scope?.into(),
                database: granted.target.database,
                schema: granted.target.schema,
                name: granted.target.name,
                columns: granted.target.columns,
            },
            privilege: granted.privilege,
            grantable: granted.grantable,
            denied: granted.denied,
        })
    }
}

/// The transposed view of rows of a result (SDB-386): a result of its own in the core.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TransposedItem {
    pub result: u32,
    pub columns: Vec<ColumnItem>,
    pub rows: u32,
}

impl From<spelaion_core::Transposed> for TransposedItem {
    fn from(t: spelaion_core::Transposed) -> Self {
        Self {
            result: u32::try_from(t.result.0).unwrap_or(u32::MAX),
            columns: t
                .columns
                .into_iter()
                .map(|c| ColumnItem {
                    name: c.name,
                    logical: c.logical.as_str().into(),
                    native_type: c.native_type,
                    masked: false,
                })
                .collect(),
            rows: u32::try_from(t.rows).unwrap_or(u32::MAX),
        }
    }
}

/// What "Load every row" would hold (SDB-386). Counts as `f64`: TypeScript numbers.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LoadEstimateItem {
    pub loaded: f64,
    pub total: f64,
    /// Roughly, in bytes; `None` with no row loaded to measure.
    pub bytes: Option<f64>,
    pub too_many: bool,
    /// Most rows a result may hold.
    pub max_rows: f64,
}

impl From<spelaion_core::LoadEstimate> for LoadEstimateItem {
    fn from(e: spelaion_core::LoadEstimate) -> Self {
        Self {
            loaded: e.loaded as f64,
            total: e.total as f64,
            bytes: e.bytes.map(|b| b as f64),
            too_many: e.too_many,
            max_rows: spelaion_core::MAX_LOADED_ROWS as f64,
        }
    }
}

/// What "Load every row" or a jump past the loaded rows estimates from: a paged query, or a
/// table data tab's table and filter.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum LoadSourceItem {
    Query {
        sql: String,
    },
    Table {
        schema: String,
        name: String,
        filter: String,
    },
}

/// Where a load of query rows ended.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum LoadOutcomeItem {
    Complete,
    Reached,
    Cancelled,
    Failed { message: String },
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LoadedRowsItem {
    pub rows: u32,
    pub outcome: LoadOutcomeItem,
}

impl From<spelaion_core::LoadedRows> for LoadedRowsItem {
    fn from(loaded: spelaion_core::LoadedRows) -> Self {
        Self {
            rows: u32::try_from(loaded.rows).unwrap_or(u32::MAX),
            outcome: match loaded.outcome {
                spelaion_core::LoadOutcome::Complete => LoadOutcomeItem::Complete,
                spelaion_core::LoadOutcome::Reached => LoadOutcomeItem::Reached,
                spelaion_core::LoadOutcome::Cancelled => LoadOutcomeItem::Cancelled,
                spelaion_core::LoadOutcome::Failed(message) => LoadOutcomeItem::Failed { message },
            },
        }
    }
}

/// The last page of a table data tab, from its rows counted now (SDB-386).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LastPageItem {
    pub total: f64,
    pub page: u32,
}

impl From<spelaion_core::LastPage> for LastPageItem {
    fn from(last: spelaion_core::LastPage) -> Self {
        Self {
            total: last.total as f64,
            page: u32::try_from(last.page).unwrap_or(u32::MAX),
        }
    }
}

/// A connection whose TLS does not check its server (SDB-395), as the core decided it.
/// What a connection's TLS leaves unchecked (SDB-395), as the core decides it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum TlsRiskItem {
    /// `disable`: nothing is encrypted.
    Unencrypted,
    /// `prefer` or `require`: encrypted, but the server's certificate is not checked.
    Unverified,
    /// A SQL login to a LocalDB instance: its password crosses the local pipe without TLS
    /// (ADR-068).
    LocalDbPassword,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TlsWarningItem {
    pub risk: TlsRiskItem,
    /// The TLS mode as the connection file writes it.
    pub mode: String,
    pub host: String,
    /// Through an SSH tunnel, AWS SSM or a Kubernetes forward: the calmer warning.
    pub tunneled: bool,
}

impl From<spelaion_core::TlsWarning> for TlsWarningItem {
    fn from(w: spelaion_core::TlsWarning) -> Self {
        Self {
            risk: match w.risk {
                spelaion_core::TlsRisk::Unencrypted => TlsRiskItem::Unencrypted,
                spelaion_core::TlsRisk::Unverified => TlsRiskItem::Unverified,
                spelaion_core::TlsRisk::LocalDbPassword => TlsRiskItem::LocalDbPassword,
            },
            mode: w.mode.into(),
            host: w.host,
            tunneled: match w.route {
                spelaion_core::TlsRoute::Tunneled => true,
                spelaion_core::TlsRoute::Direct => false,
            },
        }
    }
}

/// A part of a table, for what a duplicate keeps and what it does not (SDB-394).
#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum TablePartItem {
    Columns,
    NotNull,
    Defaults,
    PrimaryKey,
    Unique,
    Checks,
    Indexes,
    ForeignKeys,
    Identity,
    IdentityPosition,
    Comments,
    Triggers,
    Rows,
}

impl From<spelaion_core::TablePart> for TablePartItem {
    fn from(part: spelaion_core::TablePart) -> Self {
        use spelaion_core::TablePart as P;
        match part {
            P::Columns => Self::Columns,
            P::NotNull => Self::NotNull,
            P::Defaults => Self::Defaults,
            P::PrimaryKey => Self::PrimaryKey,
            P::Unique => Self::Unique,
            P::Checks => Self::Checks,
            P::Indexes => Self::Indexes,
            P::ForeignKeys => Self::ForeignKeys,
            P::Identity => Self::Identity,
            P::IdentityPosition => Self::IdentityPosition,
            P::Comments => Self::Comments,
            P::Triggers => Self::Triggers,
            P::Rows => Self::Rows,
        }
    }
}

/// An action of the explorer's Maintenance menu (SDB-392).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum MaintenanceKindItem {
    Vacuum,
    Analyze,
    RefreshMaterializedView,
    Truncate,
    EnableTriggers,
    DisableTriggers,
    Check,
    Repair,
    Optimize,
    RebuildTable,
    RebuildIndexes,
    IntegrityCheck,
    Checkpoint,
}

impl From<spelaion_core::MaintenanceKind> for MaintenanceKindItem {
    fn from(kind: spelaion_core::MaintenanceKind) -> Self {
        use spelaion_core::MaintenanceKind as K;
        match kind {
            K::Vacuum => Self::Vacuum,
            K::Analyze => Self::Analyze,
            K::RefreshMaterializedView => Self::RefreshMaterializedView,
            K::Truncate => Self::Truncate,
            K::EnableTriggers => Self::EnableTriggers,
            K::DisableTriggers => Self::DisableTriggers,
            K::Check => Self::Check,
            K::Repair => Self::Repair,
            K::Optimize => Self::Optimize,
            K::RebuildTable => Self::RebuildTable,
            K::RebuildIndexes => Self::RebuildIndexes,
            K::IntegrityCheck => Self::IntegrityCheck,
            K::Checkpoint => Self::Checkpoint,
        }
    }
}

impl From<MaintenanceKindItem> for spelaion_core::MaintenanceKind {
    fn from(kind: MaintenanceKindItem) -> Self {
        use MaintenanceKindItem as K;
        match kind {
            K::Vacuum => Self::Vacuum,
            K::Analyze => Self::Analyze,
            K::RefreshMaterializedView => Self::RefreshMaterializedView,
            K::Truncate => Self::Truncate,
            K::EnableTriggers => Self::EnableTriggers,
            K::DisableTriggers => Self::DisableTriggers,
            K::Check => Self::Check,
            K::Repair => Self::Repair,
            K::Optimize => Self::Optimize,
            K::RebuildTable => Self::RebuildTable,
            K::RebuildIndexes => Self::RebuildIndexes,
            K::IntegrityCheck => Self::IntegrityCheck,
            K::Checkpoint => Self::Checkpoint,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum IndexCleanupItem {
    Auto,
    On,
    Off,
}

#[derive(Debug, Clone, Copy, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum CheckModeItem {
    Quick,
    Fast,
    Medium,
    Extended,
    Changed,
}

/// The options of a maintenance action; each action reads only its own (the core's
/// `MaintenanceOptions`).
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MaintenanceOptionsItem {
    pub full: bool,
    pub freeze: bool,
    pub analyze: bool,
    pub disable_page_skipping: bool,
    pub skip_locked: bool,
    pub index_cleanup: Option<IndexCleanupItem>,
    pub truncate_pages: Option<bool>,
    pub verbose: bool,
    pub no_data: bool,
    pub concurrently: bool,
    pub only: bool,
    pub restart_identity: bool,
    pub cascade: bool,
    pub check_mode: Option<CheckModeItem>,
    pub quick: bool,
    pub extended: bool,
    pub use_frm: bool,
    pub local: bool,
}

impl From<MaintenanceOptionsItem> for spelaion_core::MaintenanceOptions {
    fn from(o: MaintenanceOptionsItem) -> Self {
        Self {
            full: o.full,
            freeze: o.freeze,
            analyze: o.analyze,
            disable_page_skipping: o.disable_page_skipping,
            skip_locked: o.skip_locked,
            index_cleanup: o.index_cleanup.map(|c| match c {
                IndexCleanupItem::Auto => spelaion_core::IndexCleanup::Auto,
                IndexCleanupItem::On => spelaion_core::IndexCleanup::On,
                IndexCleanupItem::Off => spelaion_core::IndexCleanup::Off,
            }),
            truncate_pages: o.truncate_pages,
            verbose: o.verbose,
            no_data: o.no_data,
            concurrently: o.concurrently,
            only: o.only,
            restart_identity: o.restart_identity,
            cascade: o.cascade,
            check_mode: o.check_mode.map(|m| match m {
                CheckModeItem::Quick => spelaion_core::CheckMode::Quick,
                CheckModeItem::Fast => spelaion_core::CheckMode::Fast,
                CheckModeItem::Medium => spelaion_core::CheckMode::Medium,
                CheckModeItem::Extended => spelaion_core::CheckMode::Extended,
                CheckModeItem::Changed => spelaion_core::CheckMode::Changed,
            }),
            quick: o.quick,
            extended: o.extended,
            use_frm: o.use_frm,
            local: o.local,
        }
    }
}

/// "Duplicate table…": what to copy (the core's `DuplicateTable`).
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateTableItem {
    pub schema: String,
    pub name: String,
    pub new_schema: String,
    pub new_name: String,
    pub with_data: bool,
    pub with_indexes: bool,
}

impl From<DuplicateTableItem> for spelaion_core::DuplicateTable {
    fn from(item: DuplicateTableItem) -> Self {
        Self {
            schema: item.schema,
            name: item.name,
            new_schema: item.new_schema,
            new_name: item.new_name,
            with_data: item.with_data,
            with_indexes: item.with_indexes,
        }
    }
}

/// What the app shows before a maintenance action runs (SDB-392).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MaintenancePlanItem {
    /// The statement as it runs, in a tab of its own.
    pub sql: String,
    /// The engine refuses it inside a transaction (VACUUM).
    pub outside_transaction: bool,
    /// What a TRUNCATE with CASCADE also empties.
    pub also_empties: Vec<String>,
}

impl From<spelaion_core::MaintenancePlan> for MaintenancePlanItem {
    fn from(plan: spelaion_core::MaintenancePlan) -> Self {
        Self {
            sql: plan.sql,
            outside_transaction: plan.outside_transaction,
            also_empties: plan.also_empties,
        }
    }
}

/// What the duplicate form shows before the copy runs (SDB-394).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DuplicatePlanItem {
    pub sql: String,
    pub kept: Vec<TablePartItem>,
    pub not_kept: Vec<TablePartItem>,
    /// The indexes and constraints may be left out on this engine.
    pub indexes_optional: bool,
}
