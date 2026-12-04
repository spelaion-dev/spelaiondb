// What an object tab shows, at the left of its object bar (ADR-100, point 2): the connection's
// logo and name, its type badge, then the schema and the object. Table data, a table's details
// (its structure, Properties, Dependencies…) and a result in its own window draw it the same.

import { useTranslation } from "react-i18next";
import { type ConnectionKey, listedConnection } from "../connectionKey";
import { connectionTooltip } from "../connectionInfo";
import { useConnectionName } from "../folders";
import { useApp } from "../store";
import { EngineIcon } from "./EngineIcon";
import { TypeBadge } from "./TypeBadge";

export function ObjectSource({ connection: key, schema, name }: {
  connection: ConnectionKey | null;
  /** The object's schema, drawn before it in `--muted`; none where the object has none. */
  schema?: string | null;
  /** The object: a table's or view's name, or where a result comes from. */
  name: string;
}) {
  const { t } = useTranslation("editor");
  const shownName = useConnectionName();
  const connection = useApp((s) => (key ? listedConnection(s.connections, key) : undefined)) ?? null;
  const kind = connection?.kind ?? null;
  return (
    <>
      <span className="object-source" title={connection ? connectionTooltip(connection) : undefined}>
        <EngineIcon engine={connection?.engine ?? null} />
        <span className="object-connection">{connection ? shownName(connection) : t("table.object.noConnection")}</span>
      </span>
      {kind && <TypeBadge type={kind} />}
      <span className="object-name" title={schema ? `${schema}.${name}` : name}>
        {schema && <span className="object-schema">{schema}</span>}
        <span className="object-table">{name}</span>
      </span>
    </>
  );
}
