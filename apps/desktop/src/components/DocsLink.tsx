// "Documentation" (SDB-759): the link of a page that needs explaining to its own page of the
// guide. It opens the system's browser, only on the click.

import { useState } from "react";
import { useTranslation } from "react-i18next";
import type { DocsPageItem } from "../bindings";
import { openDocs } from "../docs";

export function DocsLink({ page }: { page: DocsPageItem }) {
  const { t } = useTranslation();
  const [error, setError] = useState<string | null>(null);
  const open = () => {
    setError(null);
    openDocs(page).catch((e: unknown) => setError(e instanceof Error ? e.message : String(e)));
  };
  return (
    <>
      <button type="button" className="link" title={t("docs.hint")} onClick={open}>
        {t("commands.openDocs")}
      </button>
      {error && <span className="error" role="alert"> {t("docs.openError", { detail: error })}</span>}
    </>
  );
}
