// A connection type's badge (ADR-029): its name, soft in its tone from the fixed palette in
// styles.css (`.type-badge.tone-*`), which looks right in both themes; Production's is solid.
// The type comes from the core.

import { useTranslation } from "react-i18next";
import type { ConnectionTypeItem } from "../api";
import { Icon } from "./Icons";

export function TypeBadge({ type, small = false }: { type: Pick<ConnectionTypeItem, "id" | "name" | "tone" | "production" | "description">; small?: boolean }) {
  const { t } = useTranslation("editor");
  return (
    <span
      className={`badge type-badge tone-${type.tone}${small ? " type-badge-small" : ""}${type.production ? " badge-prod" : ""}`}
      data-connection-type={type.id}
      title={type.description ?? type.name}
    >
      {small ? (
        // Its own element so the explorer can drop the name where it does not fit and keep a dot or,
        // for a type the core says is production, a mark with a shape of its own (connectionMarks.ts).
        <>
          {type.production && <Icon name="production" className="type-badge-mark" />}
          <span className="type-badge-text">{type.name}</span>
        </>
      ) : type.production ? (
        t("production")
      ) : (
        type.name
      )}
    </span>
  );
}
