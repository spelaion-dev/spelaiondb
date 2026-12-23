// What is lost with an object that is dropped, by its kind (SDB-742): what the Drop dialogs say
// under the connection and the schema. It never promises more than is known: some engines can undo
// a DROP, and SpelaionDB can bring nothing back either way.

import type { ObjectTargetItem } from "./api";

/** The texts of `shell:dropFacts.lost`. */
export type DropLoss = "schema" | "rows" | "storedRows" | "foreignTable" | "view" | "column" | "index" | "constraint" | "definition" | "account";

export function dropLoss(target: ObjectTargetItem): DropLoss {
  switch (target.kind) {
    case "schema":
      return "schema";
    case "relation":
      return relationLoss(target.relation);
    case "column":
      return "column";
    case "index":
      return "index";
    case "constraint":
    case "foreignKey":
      return "constraint";
    case "schemaObject":
      return "definition";
    default: {
      const unknown: never = target;
      return unknown;
    }
  }
}

/** A relation's kind comes from its driver as text: one that is not known here may hold rows. */
function relationLoss(relation: string): DropLoss {
  switch (relation) {
    case "view":
      return "view";
    case "materialized_view":
      return "storedRows";
    case "foreign_table":
      return "foreignTable";
    default:
      return "rows";
  }
}
