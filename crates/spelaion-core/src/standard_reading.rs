//! What the core never does on an engine it reads as standard SQL (ADR-079, point 5; SDB-548).
//!
//! Such an engine has no dialect of ours, so nothing the core writes or binds is known to be read
//! by its server as the core means it. Editing rows, importing, copying rows into it, bound
//! searches, plans and transaction controls stay off there, **whatever its plugin declares**:
//! [`limit`] wraps every connection of such an engine, as it is opened, in one whose capabilities
//! say none of them, and whose `insert_rows` and `execute_bound` refuse. Every path that reads a
//! capability (an import, a copy, an edit, a data search, a plan, the session's transactions)
//! then finds it off, and the app hides what the core says is off.

use std::sync::Arc;

use async_trait::async_trait;
use spelaion_driver_api::{
    CancelHandle, Capabilities, Connection, Dependencies, DriverError, EventStream, ExecOptions,
    InsertTarget, KeepAlive, NameFilter, ObjectInfo, ObjectProperty, Partitioning, PlanMode,
    ReferencingKey, Result, SchemaColumn, SchemaInfo, SchemaObject, ServerObject, TableInfo,
    TextRows, TransactionState,
};

/// `connection`, of an engine read as standard SQL that goes by `engine` (its label, or an
/// external engine's name), without the capabilities of ADR-079's point 5. Which engines are
/// read so is `Engines::standard_reading_of`'s.
pub(crate) fn limit(engine: String, connection: Box<dyn Connection>) -> Box<dyn Connection> {
    let capabilities = without_data_changes(connection.capabilities());
    Box::new(StandardReading {
        inner: connection,
        capabilities,
        engine,
    })
}

/// `declared` without what the core keeps off on an engine read as standard SQL. Cancel and
/// schemas stay as declared: they write nothing.
fn without_data_changes(declared: &Capabilities) -> Capabilities {
    Capabilities {
        transactions: false,
        cancel: declared.cancel,
        explain: false,
        editable_results: false,
        schemas: declared.schemas,
        insert_rows: false,
        bound_params: false,
        insert_bytes: false,
    }
}

/// Why `engine`'s connection does not do `what`, in the words the user reads.
fn refusal(engine: &str, what: &str) -> DriverError {
    DriverError::Other(format!(
        "SpelaionDB reads {engine}'s SQL as standard SQL, having no dialect of its own for it, so \
         it does not {what} there (ADR-079)"
    ))
}

/// A connection of an engine read as standard SQL: everything is the plugin's connection's,
/// except the capabilities and the two calls that would load or bind values.
struct StandardReading {
    inner: Box<dyn Connection>,
    capabilities: Capabilities,
    engine: String,
}

#[async_trait]
impl Connection for StandardReading {
    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    async fn execute(&self, sql: &str, opts: &ExecOptions) -> Result<EventStream> {
        self.inner.execute(sql, opts).await
    }

    async fn execute_plan(&self, sql: &str, mode: PlanMode) -> Result<EventStream> {
        self.inner.execute_plan(sql, mode).await
    }

    async fn execute_bound(
        &self,
        _sql: &str,
        _params: Vec<String>,
        _opts: &ExecOptions,
    ) -> Result<EventStream> {
        Err(refusal(&self.engine, "bind values to a statement"))
    }

    async fn execute_request(
        &self,
        request: serde_json::Value,
        opts: &ExecOptions,
    ) -> Result<EventStream> {
        self.inner.execute_request(request, opts).await
    }

    fn cancel_handle(&self) -> Arc<dyn CancelHandle> {
        self.inner.cancel_handle()
    }

    async fn server_version(&self) -> Result<String> {
        self.inner.server_version().await
    }

    async fn keep_alive(&self) -> Result<KeepAlive> {
        self.inner.keep_alive().await
    }

    async fn transaction_state(&self) -> Result<TransactionState> {
        self.inner.transaction_state().await
    }

    fn is_closed(&self) -> bool {
        self.inner.is_closed()
    }

    async fn current_database(&self) -> Result<Option<String>> {
        self.inner.current_database().await
    }

    async fn database_context(&self) -> Result<Option<String>> {
        self.inner.database_context().await
    }

    async fn select_database(&self, database: &str) -> Result<()> {
        self.inner.select_database(database).await
    }

    async fn list_databases(&self) -> Result<Vec<String>> {
        self.inner.list_databases().await
    }

    async fn list_schemas(&self) -> Result<Vec<SchemaInfo>> {
        self.inner.list_schemas().await
    }

    async fn list_objects(&self, schema: &str) -> Result<Vec<ObjectInfo>> {
        self.inner.list_objects(schema).await
    }

    async fn describe_table(&self, schema: &str, name: &str) -> Result<TableInfo> {
        self.inner.describe_table(schema, name).await
    }

    async fn list_referencing_keys(&self, schema: &str, name: &str) -> Result<Vec<ReferencingKey>> {
        self.inner.list_referencing_keys(schema, name).await
    }

    async fn object_properties(&self, schema: &str, name: &str) -> Result<Vec<ObjectProperty>> {
        self.inner.object_properties(schema, name).await
    }

    async fn table_partitions(&self, schema: &str, name: &str) -> Result<Option<Partitioning>> {
        self.inner.table_partitions(schema, name).await
    }

    async fn object_dependencies(&self, schema: &str, name: &str) -> Result<Option<Dependencies>> {
        self.inner.object_dependencies(schema, name).await
    }

    async fn list_columns(&self, schema: &str) -> Result<Vec<SchemaColumn>> {
        self.inner.list_columns(schema).await
    }

    async fn describe_tables(&self, schema: &str) -> Result<Option<Vec<TableInfo>>> {
        self.inner.describe_tables(schema).await
    }

    async fn list_schema_objects(&self, schema: &str) -> Result<Vec<SchemaObject>> {
        self.inner.list_schema_objects(schema).await
    }

    async fn list_server_objects(&self) -> Result<Vec<ServerObject>> {
        self.inner.list_server_objects().await
    }

    async fn list_schemas_matching(&self, filter: &NameFilter) -> Result<Vec<SchemaInfo>> {
        self.inner.list_schemas_matching(filter).await
    }

    async fn list_objects_matching(
        &self,
        schema: &str,
        filter: &NameFilter,
    ) -> Result<Vec<ObjectInfo>> {
        self.inner.list_objects_matching(schema, filter).await
    }

    async fn list_schema_objects_matching(
        &self,
        schema: &str,
        filter: &NameFilter,
    ) -> Result<Vec<SchemaObject>> {
        self.inner
            .list_schema_objects_matching(schema, filter)
            .await
    }

    async fn server_object_definition(&self, object: &ServerObject) -> Result<String> {
        self.inner.server_object_definition(object).await
    }

    async fn object_definition(&self, object: &SchemaObject) -> Result<String> {
        self.inner.object_definition(object).await
    }

    async fn relation_definition(&self, schema: &str, name: &str) -> Result<String> {
        self.inner.relation_definition(schema, name).await
    }

    async fn procedure_call(&self, object: &SchemaObject) -> Result<String> {
        self.inner.procedure_call(object).await
    }

    async fn insert_rows(&self, _target: &InsertTarget, _rows: TextRows) -> Result<u64> {
        Err(refusal(&self.engine, "import or copy rows"))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use spelaion_config::Engine;
    use spelaion_driver_api::ExecEvent;

    use super::*;

    /// A plugin's connection that declares everything, and counts what reaches it.
    struct DeclaresEverything {
        capabilities: Capabilities,
        inserts: Arc<AtomicUsize>,
        bound: Arc<AtomicUsize>,
    }

    struct NoCancel;

    #[async_trait]
    impl CancelHandle for NoCancel {
        async fn cancel(&self) -> Result<()> {
            Ok(())
        }
    }

    fn everything() -> Capabilities {
        Capabilities {
            transactions: true,
            cancel: true,
            explain: true,
            editable_results: true,
            schemas: true,
            insert_rows: true,
            bound_params: true,
            insert_bytes: true,
        }
    }

    #[async_trait]
    impl Connection for DeclaresEverything {
        fn capabilities(&self) -> &Capabilities {
            &self.capabilities
        }
        async fn execute(&self, _sql: &str, _opts: &ExecOptions) -> Result<EventStream> {
            Ok(Box::pin(futures_util::stream::iter(vec![Ok(
                ExecEvent::Done {
                    rows_affected: Some(0),
                },
            )])))
        }
        async fn execute_bound(
            &self,
            _sql: &str,
            _params: Vec<String>,
            _opts: &ExecOptions,
        ) -> Result<EventStream> {
            self.bound.fetch_add(1, Ordering::SeqCst);
            self.execute("", &ExecOptions::default()).await
        }
        fn cancel_handle(&self) -> Arc<dyn CancelHandle> {
            Arc::new(NoCancel)
        }
        async fn server_version(&self) -> Result<String> {
            Ok("1".into())
        }
        async fn list_schemas(&self) -> Result<Vec<SchemaInfo>> {
            Ok(Vec::new())
        }
        async fn list_objects(&self, _schema: &str) -> Result<Vec<ObjectInfo>> {
            Ok(Vec::new())
        }
        async fn describe_table(&self, _schema: &str, _name: &str) -> Result<TableInfo> {
            Err(DriverError::Other("no tables".into()))
        }
        async fn insert_rows(&self, _target: &InsertTarget, _rows: TextRows) -> Result<u64> {
            self.inserts.fetch_add(1, Ordering::SeqCst);
            Ok(1)
        }
    }

    fn plugin() -> (Box<dyn Connection>, Arc<AtomicUsize>, Arc<AtomicUsize>) {
        let inserts = Arc::new(AtomicUsize::new(0));
        let bound = Arc::new(AtomicUsize::new(0));
        let connection = DeclaresEverything {
            capabilities: everything(),
            inserts: inserts.clone(),
            bound: bound.clone(),
        };
        (Box::new(connection), inserts, bound)
    }

    /// Every engine read as standard SQL gets none of point 5's capabilities, however much its
    /// plugin declares, and neither loading nor binding values reaches the plugin.
    #[tokio::test]
    async fn an_engine_read_as_standard_sql_gets_no_data_changes_whatever_its_plugin_declares() {
        for engine in Engine::ALL
            .into_iter()
            .filter(|engine| engine.reads_as_standard_sql())
        {
            let (connection, inserts, bound) = plugin();
            let limited = limit(engine.label().to_string(), connection);
            let capabilities = limited.capabilities();
            assert_eq!(
                capabilities,
                &Capabilities {
                    transactions: false,
                    cancel: true,
                    explain: false,
                    editable_results: false,
                    schemas: true,
                    insert_rows: false,
                    bound_params: false,
                    insert_bytes: false,
                },
                "{}",
                engine.as_str()
            );
            let target = InsertTarget {
                schema: String::new(),
                table: "t".into(),
                columns: vec!["a".into()],
            };
            let refused = limited
                .insert_rows(&target, TextRows::builder(1).finish())
                .await
                .unwrap_err()
                .to_string();
            assert!(refused.contains("standard SQL"), "{refused}");
            assert!(refused.contains(engine.label()), "{refused}");
            let refused = match limited
                .execute_bound("select ?", vec!["1".into()], &ExecOptions::default())
                .await
            {
                Ok(_) => panic!("{}: a bound statement ran", engine.as_str()),
                Err(error) => error.to_string(),
            };
            assert!(refused.contains("standard SQL"), "{refused}");
            assert_eq!(inserts.load(Ordering::SeqCst), 0, "{}", engine.as_str());
            assert_eq!(bound.load(Ordering::SeqCst), 0, "{}", engine.as_str());
            // What it does run still reaches the plugin.
            assert!(
                limited
                    .execute("select 1", &ExecOptions::default())
                    .await
                    .is_ok()
            );
        }
    }
}
