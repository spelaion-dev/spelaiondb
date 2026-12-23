// What a Drop dialog is about (SDB-742, docs/ui/dialogs-and-states.md): the connection by name,
// with its type, the database and the schema the object is in, and what is lost with it.

import { useTranslation } from "react-i18next";
import { explorerDatabase } from "../connect";
import { databaseOf, listedConnection, type ConnectionKey } from "../connectionKey";
import type { DropLoss } from "../dropLoss";
import { useConnectionName } from "../folders";
import { useApp } from "../store";
import { TypeBadge } from "./TypeBadge";

export function DropFacts({ id, identity, schema, loss }: {
  /** What describes the dialog, for its `describedBy`. */
  id: string;
  identity: ConnectionKey;
  /** The schema the object is in; empty where there is none (an account, the schema itself). */
  schema: string;
  loss: DropLoss;
}) {
  const { t } = useTranslation("shell");
  const connection = useApp((s) => listedConnection(s.connections, identity));
  const connectionName = useConnectionName();
  // Another database of its connection than its own (ADR-074).
  const database = databaseOf(identity);
  // Where a schema is a database (MySQL, MariaDB) it is called so.
  const place = schema === "" ? null : { label: t(explorerDatabase(identity, schema) === undefined ? "dropFacts.schema" : "dropFacts.database"), name: schema };
  return (
    <div id={id} className="drop-facts">
      <dl className="dialog-facts">
        {connection && (
          <>
            <dt>{t("dropFacts.connection")}</dt>
            <dd className="dialog-facts-connection">
              <span>{connectionName(connection)}</span>
              {connection.kind && <TypeBadge type={connection.kind} small />}
            </dd>
          </>
        )}
        {database && (
          <>
            <dt>{t("dropFacts.database")}</dt>
            <dd>{database}</dd>
          </>
        )}
        {place && (
          <>
            <dt>{place.label}</dt>
            <dd>{place.name}</dd>
          </>
        )}
      </dl>
      <p className="drop-loss">{t(`dropFacts.lost.${loss}`)}</p>
    </div>
  );
}
