// What an object tab shows, at the left of its object bar (ADR-100, point 2): the connection's
// logo and name, its type badge, then the schema and the object. Table data, a table's details
// (its structure, Properties, Dependencies…), a result in its own window, the ER diagram, a
// notebook and the process monitor draw it the same.

import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { type ConnectionKey, listedConnection } from "../connectionKey";
import { connectionTooltip } from "../connectionInfo";
import { useConnectionName } from "../folders";
import { useApp } from "../store";
import { EngineIcon } from "./EngineIcon";
import { TypeBadge } from "./TypeBadge";

export function ObjectSource({ connection: key, schema, name, picker }: {
  connection: ConnectionKey | null;
  /** The object's schema, drawn before it in `--muted`; none where the object has none. */
  schema?: string | null;
  /** The object: a table's or view's name, a diagram or a notebook, or where a result comes
   *  from. None where the connection itself is the object (the process monitor): its name is
   *  then drawn as the object. */
  name?: string;
  /** Drawn in place of the connection's name where the tab's connection can be changed (a
   *  notebook's connection picker). */
  picker?: ReactNode;
}) {
  const { t } = useTranslation("editor");
  const shownName = useConnectionName();
  const connection = useApp((s) => (key ? listedConnection(s.connections, key) : undefined)) ?? null;
  const kind = connection?.kind ?? null;
  return (
    <>
      <span className={name === undefined ? "object-source object-source-only" : "object-source"} title={connection && !picker ? connectionTooltip(connection) : undefined}>
        <EngineIcon engine={connection?.engineMark ?? null} fallback={connection?.engine ?? null} />
        {picker ?? <span className="object-connection">{connection ? shownName(connection) : t("table.object.noConnection")}</span>}
      </span>
      {kind && <TypeBadge type={kind} />}
      {name !== undefined && (
        <span className="object-name" title={schema ? `${schema}.${name}` : name}>
          {schema && <span className="object-schema">{schema}</span>}
          <span className="object-table">{name}</span>
        </span>
      )}
    </>
  );
}
