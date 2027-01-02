'use client';

import type { Palette } from "../lib/nodePalette";
import type { CodeMapMapping, DiagramData, LayoutUpdate, Point } from "../lib/types";

export type NodeCreateDirection = "up" | "right" | "down" | "left";

export interface DiagramCanvasProps {
  palette: Palette;
  onAddNode?: () => void;
  addDisabled?: boolean;
  diagram: DiagramData;
  onNodeMove: (id: string, position: Point | null) => void;
  onLayoutUpdate?: (update: LayoutUpdate) => void;
  onEdgeMove: (id: string, points: Point[] | null) => void;
  onSvgMarkupChange?: (markup: string) => void;
  selectedNodeId: string | null;
  selectedEdgeId: string | null;
  onSelectNode: (id: string | null) => void;
  onSelectEdge: (id: string | null) => void;
  onCreateNode: (fromId: string, direction: NodeCreateDirection) => Promise<void>;
  onDragStateChange?: (dragging: boolean) => void;
  onDeleteNode: (id: string) => Promise<void> | void;
  onDeleteEdge: (id: string) => Promise<void> | void;
  codeMapMapping?: CodeMapMapping | null;
}
