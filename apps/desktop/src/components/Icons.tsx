// The app's one icon set, Lucide (`lucide-react`, ISC), behind one component (SDB-73,
// docs/ui-guidelines.md): 16px, 20px in the activity bar, drawn with one lighter stroke
// (`ICON_STROKE`, ADR-099) with round caps and joins, in `currentColor`, hidden from assistive
// technology (the button around it carries the name).
// Each icon is imported on its own, so only the ones listed here reach the bundle.

import {
  Activity,
  AlignLeft,
  ArrowDown,
  ArrowUp,
  ArrowUpRight,
  Bookmark,
  CaseSensitive,
  ChartColumn,
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  ChevronsDownUp,
  ChevronsLeft,
  ChevronsRight,
  Circle,
  CircleX,
  Columns3,
  Copy,
  CopyPlus,
  Database,
  Ellipsis,
  FileCode,
  FileDown,
  FilePlus2,
  FileText,
  Folder,
  FolderOpen,
  GitFork,
  History,
  Info,
  KeyRound,
  Layers,
  Link,
  Link2,
  List,
  ListChecks,
  ListVideo,
  LoaderCircle,
  type LucideIcon,
  Maximize2,
  Menu,
  Minimize2,
  Minus,
  Network,
  NotebookText,
  OctagonAlert,
  PanelLeftClose,
  PanelRight,
  PictureInPicture2,
  Pin,
  Play,
  Plug,
  Plus,
  RectangleVertical,
  RefreshCw,
  Redo2,
  Regex,
  Replace,
  ReplaceAll,
  RotateCcw,
  Rows3,
  Save,
  Scan,
  Search,
  Settings,
  ShieldAlert,
  Sigma,
  SlidersHorizontal,
  Square,
  SquarePlus,
  Star,
  Table,
  TableProperties,
  TextSelect,
  Trash2,
  TriangleAlert,
  Undo2,
  WholeWord,
  Workflow,
  WrapText,
  X,
  Zap,
} from "lucide-react";

/** The icons the app uses, by what they mean here. */
const ICONS = {
  x: X,
  plus: Plus,
  minus: Minus,
  pin: Pin,
  maximize: Maximize2,
  minimize: Minimize2,
  // Results shown in a window of their own (SDB-30).
  detach: PictureInPicture2,
  folderOpen: FolderOpen,
  link: Link,
  arrowUpRight: ArrowUpRight,
  sigma: Sigma,
  chevronRight: ChevronRight,
  chevronLeft: ChevronLeft,
  chevronsLeft: ChevronsLeft,
  chevronsRight: ChevronsRight,
  // A query plan: steps in a tree.
  plan: Network,
  chart: ChartColumn,
  scan: Scan,
  refresh: RefreshCw,
  // Rows stacked into groups.
  group: Layers,
  // A record shown as name and value columns.
  transpose: TableProperties,
  // The neutral mark of an engine without a licensed one (SDB-363).
  database: Database,
  // A connection of a Production type whose name does not fit in its explorer row (SDB-735).
  production: OctagonAlert,
  shieldAlert: ShieldAlert,
  star: Star,
  // A step's state: waiting, running, done, failed, cancelled (`minus` and `x` too).
  waiting: Circle,
  running: LoaderCircle,
  check: Check,
  stopped: Square,
  arrowUp: ArrowUp,
  arrowDown: ArrowDown,
  // The activity bar's views (the explorer is `database`).
  processes: Activity,
  search: Search,
  history: History,
  saved: Bookmark,
  // The Tasks view (ADR-089).
  tasks: ListChecks,
  // The MCP page: a plug, what an assistant connects to (ADR-099).
  mcp: Plug,
  settings: Settings,
  // A tab's kind: a query, a SQL file, table data, a table's details, an ER diagram, a notebook.
  query: FileCode,
  file: FileText,
  table: Table,
  details: Info,
  diagram: Workflow,
  notebook: NotebookText,
  // The editor's action column (cancel is `stopped`, filled).
  run: Play,
  runScript: ListVideo,
  runOptions: SlidersHorizontal,
  menu: Menu,
  // What does not fit in the column.
  more: Ellipsis,
  format: AlignLeft,
  save: Save,
  saveAs: FilePlus2,
  warning: TriangleAlert,
  // The explorer: an expander, its header's tools and its nodes (a table is `table`, a node's
  // properties `details`).
  chevronDown: ChevronDown,
  collapseAll: ChevronsDownUp,
  plug: Plug,
  folder: Folder,
  columns: Columns3,
  column: RectangleVertical,
  key: KeyRound,
  foreignKey: Link2,
  indexes: List,
  trigger: Zap,
  partitions: Rows3,
  dependencies: GitFork,
  // A table data tab's edits, and the result's side panel (the cell viewer).
  addRow: SquarePlus,
  duplicateRow: CopyPlus,
  delete: Trash2,
  revert: RotateCcw,
  undo: Undo2,
  redo: Redo2,
  discard: CircleX,
  sidePanel: PanelRight,
  // The cell panel's value toolbar: Wrap text, Copy value (`check` once copied), Save to file….
  wrap: WrapText,
  copy: Copy,
  saveFile: FileDown,
  // The SQL editor's find and replace (SDB-716).
  matchCase: CaseSensitive,
  wholeWord: WholeWord,
  regexp: Regex,
  selectMatches: TextSelect,
  replace: Replace,
  replaceAll: ReplaceAll,
  // "Hide side panel" (SDB-451).
  panelHide: PanelLeftClose,
} satisfies Record<string, LucideIcon>;

export type IconName = keyof typeof ICONS;

/** The width of every icon's stroke on Lucide's 24px grid (ADR-099), lighter than Lucide's 2.
 *  `Icon` draws with it, and so does anything that draws one of Lucide's shapes itself (the
 *  result grid's canvas, through `PATHS`). */
export const ICON_STROKE = 1.6;

/** Lucide's shapes as paths on its 24px grid, for the result grid's canvas, which draws a key
 *  column's mark, a foreign key cell's link and a column's sort direction itself and cannot hold
 *  a component. */
export const PATHS = {
  // `link`: a foreign key, in its header and as the link on its cells (ADR-100).
  link: ["M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71", "M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"],
  // `key`: a primary key column's header (ADR-100); its circle as a path.
  key: ["m2 21 9.6-9.6", "m7.5 15.5 2.3 2.3a1 1 0 0 1 0 1.4l-2.1 2.1a1 1 0 0 1-1.4 0L4 19", "M21 7.5a5.5 5.5 0 1 1-11 0a5.5 5.5 0 1 1 11 0"],
  // A column's sort direction in the grid's header, drawn on the same canvas.
  arrowUp: ["m5 12 7-7 7 7", "M12 19V5"],
  arrowDown: ["M12 5v14", "m19 12-7 7-7-7"],
};

/** One icon. `filled` fills its outline, for a toggle that is on (a default's star). The size is
 *  16, or 20 in the activity bar (a place's CSS may draw it smaller, as a result tab's 12px pin).
 *  `className` adds a place's own class (a tab's kind takes the tab's colour) to `icon`. */
export function Icon({ name, size = 16, filled = false, className }: { name: IconName; size?: 16 | 20; filled?: boolean; className?: string }) {
  const Shape = ICONS[name];
  return <Shape className={className ? `icon ${className}` : "icon"} size={size} strokeWidth={ICON_STROKE} strokeLinecap="round" strokeLinejoin="round" fill={filled ? "currentColor" : "none"} aria-hidden="true" focusable="false" />;
}
