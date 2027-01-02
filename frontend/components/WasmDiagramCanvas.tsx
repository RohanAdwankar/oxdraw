'use client';

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { PointerEvent as ReactPointerEvent } from "react";
import type { WheelEvent as ReactWheelEvent } from "react";
import Icon from "./Icon";
import { paintNodes } from "../lib/nodePalette";
import type { DiagramCanvasProps, NodeCreateDirection } from "./diagramCanvasTypes";
import { createWasmEditor, type WasmEditorCore } from "../lib/wasmEditor";
import type { LayoutUpdate, Point } from "../lib/types";

type DragKind = "node" | "edge" | "subgraph" | "gantt";

interface ActiveDrag {
  kind: DragKind;
  id: string;
  pointerId: number;
}

interface EdgeVm {
  id: string;
  overridePoints?: Point[];
}

interface DiagramVm {
  edges?: EdgeVm[];
}

type UnknownEntryMap<T> = Record<string, T> | Map<string, T> | null | undefined;

function toDiagramPoint(svg: SVGSVGElement, clientX: number, clientY: number): Point | null {
  const ctm = svg.getScreenCTM();
  if (!ctm) {
    return null;
  }
  const point = svg.createSVGPoint();
  point.x = clientX;
  point.y = clientY;
  const transformed = point.matrixTransform(ctm.inverse());
  return { x: transformed.x, y: transformed.y };
}

function applyLayoutPatch(
  patch: unknown,
  onLayoutUpdate: DiagramCanvasProps["onLayoutUpdate"],
  onNodeMove: DiagramCanvasProps["onNodeMove"],
  onEdgeMove: DiagramCanvasProps["onEdgeMove"]
) {
  if (!patch || typeof patch !== "object") {
    return;
  }

  const mapEntries = <T,>(value: UnknownEntryMap<T>): Array<[string, T]> => {
    if (!value) {
      return [];
    }
    if (value instanceof Map) {
      return Array.from(value.entries());
    }
    return Object.entries(value);
  };

  const payload = patch as {
    nodes?: UnknownEntryMap<Point | null>;
    edges?: UnknownEntryMap<{ points?: Point[] | null } | null>;
    ganttTasks?: UnknownEntryMap<{ startDay?: number; endDay?: number } | null>;
    gantt_tasks?: UnknownEntryMap<{ start_day?: number; end_day?: number } | null>;
  };

  const nodeEntries = mapEntries(payload.nodes);
  const edgeEntries = mapEntries(payload.edges);
  const ganttEntriesCamel = mapEntries(payload.ganttTasks);
  const ganttEntriesSnake = mapEntries(payload.gantt_tasks).map(([id, value]) => [
    id,
    value
      ? {
          startDay: value.start_day,
          endDay: value.end_day,
        }
      : null,
  ]) as Array<[string, { startDay?: number; endDay?: number } | null]>;
  const ganttEntries =
    ganttEntriesCamel.length > 0 ? ganttEntriesCamel : ganttEntriesSnake;

  const hasNodes = nodeEntries.length > 0;
  const hasEdges = edgeEntries.length > 0;
  const hasGanttTasks = ganttEntries.length > 0;

  if (!hasNodes && !hasEdges && !hasGanttTasks) {
    return;
  }

  if (onLayoutUpdate) {
    const update: LayoutUpdate = {};
    if (nodeEntries.length > 0) {
      update.nodes = Object.fromEntries(nodeEntries);
    }
    if (edgeEntries.length > 0) {
      const normalized: Record<string, { points?: Point[] | null }> = {};
      for (const [edgeId, value] of edgeEntries) {
        normalized[edgeId] = value ?? { points: null };
      }
      update.edges = normalized;
    }
    if (ganttEntries.length > 0) {
      update.ganttTasks = Object.fromEntries(ganttEntries);
    }
    onLayoutUpdate(update);
    return;
  }

  for (const [nodeId, value] of nodeEntries) {
    onNodeMove(nodeId, value);
  }
  for (const [edgeId, value] of edgeEntries) {
    onEdgeMove(edgeId, value?.points ?? null);
  }
}

function pickEdgeHandleIndex(core: WasmEditorCore, edgeId: string, point: Point): number {
  const vm = core.viewModel() as DiagramVm;
  const edge = vm.edges?.find((entry) => entry.id === edgeId);
  const points = edge?.overridePoints ?? [];
  if (points.length === 0) {
    return 0;
  }
  let bestIndex = 0;
  let bestDistance = Number.POSITIVE_INFINITY;
  for (let index = 0; index < points.length; index += 1) {
    const candidate = points[index];
    const dx = candidate.x - point.x;
    const dy = candidate.y - point.y;
    const distance = dx * dx + dy * dy;
    if (distance < bestDistance) {
      bestDistance = distance;
      bestIndex = index;
    }
  }
  return bestIndex;
}

const NUDGE_PIXELS = 10;
const ZOOM_MIN = 0.01;
const ZOOM_MAX = 3;
const ZOOM_STEP = 1.15;

export default function WasmDiagramCanvas({
  diagram,
  onAddNode,
  addDisabled,
  onNodeMove,
  onEdgeMove,
  onLayoutUpdate,
  palette, onSvgMarkupChange,
  selectedNodeId,
  onSelectNode,
  onSelectEdge,
  onCreateNode,
  onDragStateChange,
}: DiagramCanvasProps) {
  const [pan, setPan] = useState(false);
  const origin = useRef<Point | null>(null);
  const autoFit = useRef(true);
  const wrapperRef = useRef<HTMLDivElement | null>(null);
  const [rawSvg, setSvgMarkup] = useState("");
  const svgMarkup = useMemo(() => paintNodes(rawSvg, diagram.nodes, palette), [rawSvg, diagram.nodes, palette]);
  useEffect(() => { onSvgMarkupChange?.(svgMarkup); }, [onSvgMarkupChange, svgMarkup]);
  const [error, setError] = useState<string | null>(null);
  const [transform, setTransform] = useState({ x: 0, y: 0, scale: 1 });
  const coreRef = useRef<WasmEditorCore | null>(null);
  const dragRef = useRef<ActiveDrag | null>(null);
  const [selectedBounds, setSelectedBounds] = useState<DOMRect | null>(null);

  const renderFromCore = useCallback(() => {
    if (!coreRef.current) {
      return;
    }
    const nextMarkup = coreRef.current.renderSvg();
    setSvgMarkup(nextMarkup);
  }, []);

  const fit = useCallback(() => {
    const box = wrapperRef.current;
    const svg = box?.querySelector(".drawing > svg");
    if (!box || !svg) return;
    autoFit.current = true;
    const scale = Math.min(1.4, (box.clientWidth - 24) / svg.clientWidth, (box.clientHeight - 70) / svg.clientHeight);
    setTransform({ x: 0, y: 0, scale: Math.max(0.01, scale) });
  }, []);

  useEffect(() => {
    const box = wrapperRef.current;
    if (!box || !svgMarkup) return;
    const observer = new ResizeObserver(() => {
      if (autoFit.current) fit();
    });
    observer.observe(box);
    return () => observer.disconnect();
  }, [fit, svgMarkup]);

  const zoomIn = useCallback(() => {
    autoFit.current = false;
    setTransform((prev) => ({ ...prev, scale: Math.min(ZOOM_MAX, prev.scale * ZOOM_STEP) }));
  }, []);

  const zoomOut = useCallback(() => {
    autoFit.current = false;
    setTransform((prev) => ({ ...prev, scale: Math.max(ZOOM_MIN, prev.scale / ZOOM_STEP) }));
  }, []);

  const resetZoom = useCallback(() => {
    autoFit.current = false;
    setTransform({ x: 0, y: 0, scale: 1 });
  }, []);

  useEffect(() => {
    let cancelled = false;
    const init = async () => {
      try {
        const core = await createWasmEditor(diagram.source, diagram.background);
        if (cancelled) {
          return;
        }
        coreRef.current = core;
        dragRef.current = null;
        setError(null);
        const nextMarkup = core.renderSvg();
        setSvgMarkup(nextMarkup);
      } catch (err) {
        if (cancelled) {
          return;
        }
        const message = err instanceof Error ? err.message : "Failed to initialize WASM editor";
        setError(message);
      }
    };
    void init();
    return () => {
      cancelled = true;
    };
  }, [diagram.background, diagram.source]);

  useEffect(() => {
    const svg = wrapperRef.current?.querySelector("svg");
    if (!svg) {
      return;
    }
    for (const group of svg.querySelectorAll<SVGGElement>("g.node[data-id]")) {
      const id = group.getAttribute("data-id");
      group.classList.toggle("selected", id === selectedNodeId);
    }
    if (!selectedNodeId || diagram.kind !== "flowchart") {
      setSelectedBounds(null);
      return;
    }
    const selected = Array.from(svg.querySelectorAll<SVGGElement>("g.node[data-id]"))
      .find((group) => group.getAttribute("data-id") === selectedNodeId);
    if (!selected) {
      setSelectedBounds(null);
      return;
    }
    setSelectedBounds(selected.getBoundingClientRect());
  }, [diagram.kind, selectedNodeId, svgMarkup, transform]);

  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent) => {
      if (!selectedNodeId || event.metaKey || event.ctrlKey || event.altKey) {
        return;
      }
      let dx = 0;
      let dy = 0;
      if (event.key === "ArrowUp") {
        dy = -NUDGE_PIXELS;
      } else if (event.key === "ArrowDown") {
        dy = NUDGE_PIXELS;
      } else if (event.key === "ArrowLeft") {
        dx = -NUDGE_PIXELS;
      } else if (event.key === "ArrowRight") {
        dx = NUDGE_PIXELS;
      } else {
        return;
      }
      const core = coreRef.current;
      if (!core) {
        return;
      }
      try {
        const patch = core.nudgeNode(selectedNodeId, dx, dy);
        applyLayoutPatch(patch, onLayoutUpdate, onNodeMove, onEdgeMove);
        renderFromCore();
        event.preventDefault();
      } catch (err) {
        const message = err instanceof Error ? err.message : "Failed to nudge node";
        setError(message);
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [onEdgeMove, onLayoutUpdate, onNodeMove, renderFromCore, selectedNodeId]);

  const handlePointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    if (pan) {
      autoFit.current = false;
      origin.current = { x: event.clientX - transform.x, y: event.clientY - transform.y };
      event.currentTarget.setPointerCapture(event.pointerId);
      return;
    }
    const core = coreRef.current;
    if (!core) {
      return;
    }

    const svg = wrapperRef.current?.querySelector<SVGSVGElement>(".drawing > svg");
    if (!svg) {
      return;
    }

    const point = toDiagramPoint(svg, event.clientX, event.clientY);
    if (!point) {
      return;
    }

    const target = event.target as Element;
    const createArrow = target.closest(".node-create-arrow[data-node-id][data-direction]");
    const ganttTaskGroup = target.closest("g.gantt-task[data-task-id]");
    const subgraphGroup = target.closest("g.subgraph[data-id]");
    const nodeGroup = target.closest("g.node[data-id]");
    const edgeGroup = target.closest("g.edge[data-id]");

    if (createArrow) {
      const fromId = createArrow.getAttribute("data-node-id");
      const direction = createArrow.getAttribute("data-direction") as NodeCreateDirection | null;
      if (!fromId || !direction) {
        return;
      }
      void onCreateNode(fromId, direction);
      event.preventDefault();
      return;
    }

    if (ganttTaskGroup) {
      const taskId = ganttTaskGroup.getAttribute("data-task-id");
      if (!taskId) {
        return;
      }
      onSelectEdge(null);
      onSelectNode(taskId);
      const handle = target.closest(".gantt-handle[data-drag-kind]");
      const mode = handle?.getAttribute("data-drag-kind") ?? "move";
      try {
        core.beginGanttTaskDrag(taskId, mode, point.x);
        dragRef.current = { kind: "gantt", id: taskId, pointerId: event.pointerId };
        onDragStateChange?.(true);
        (event.currentTarget as HTMLDivElement).setPointerCapture(event.pointerId);
        event.preventDefault();
      } catch (err) {
        const message = err instanceof Error ? err.message : "Failed to start gantt drag";
        setError(message);
      }
      return;
    }

    if (subgraphGroup) {
      const subgraphId = subgraphGroup.getAttribute("data-id");
      if (!subgraphId) {
        return;
      }
      onSelectNode(null);
      onSelectEdge(null);
      try {
        core.beginSubgraphDrag(subgraphId, point.x, point.y);
        dragRef.current = { kind: "subgraph", id: subgraphId, pointerId: event.pointerId };
        onDragStateChange?.(true);
        (event.currentTarget as HTMLDivElement).setPointerCapture(event.pointerId);
        event.preventDefault();
      } catch (err) {
        const message = err instanceof Error ? err.message : "Failed to start subgraph drag";
        setError(message);
      }
      return;
    }

    if (nodeGroup) {
      const nodeId = nodeGroup.getAttribute("data-id");
      if (!nodeId) {
        return;
      }
      onSelectEdge(null);
      onSelectNode(nodeId);

      try {
        core.beginNodeDrag(nodeId, point.x, point.y);
        dragRef.current = { kind: "node", id: nodeId, pointerId: event.pointerId };
        onDragStateChange?.(true);
        (event.currentTarget as HTMLDivElement).setPointerCapture(event.pointerId);
        event.preventDefault();
      } catch (err) {
        const message = err instanceof Error ? err.message : "Failed to start node drag";
        setError(message);
      }
      return;
    }

    if (edgeGroup) {
      const edgeId = edgeGroup.getAttribute("data-id");
      if (!edgeId) {
        return;
      }
      onSelectNode(null);
      onSelectEdge(edgeId);
      try {
        const index = pickEdgeHandleIndex(core, edgeId, point);
        core.beginEdgeDrag(edgeId, index);
        core.updateEdgeDrag(point.x, point.y);
        dragRef.current = { kind: "edge", id: edgeId, pointerId: event.pointerId };
        onDragStateChange?.(true);
        (event.currentTarget as HTMLDivElement).setPointerCapture(event.pointerId);
        event.preventDefault();
      } catch (err) {
        const message = err instanceof Error ? err.message : "Failed to start edge drag";
        setError(message);
      }
      return;
    }

    onSelectNode(null);
    onSelectEdge(null);
  };

  const handlePointerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (origin.current) {
      const x = event.clientX - origin.current.x;
      const y = event.clientY - origin.current.y;
      setTransform(prev => ({...prev, x, y}));
      return;
    }
    const core = coreRef.current;
    const active = dragRef.current;
    if (!core || !active || active.pointerId !== event.pointerId) {
      return;
    }

    const svg = wrapperRef.current?.querySelector<SVGSVGElement>(".drawing > svg");
    if (!svg) {
      return;
    }

    const point = toDiagramPoint(svg, event.clientX, event.clientY);
    if (!point) {
      return;
    }

    try {
      if (active.kind === "node") {
        core.updateNodeDrag(point.x, point.y);
      } else if (active.kind === "edge") {
        core.updateEdgeDrag(point.x, point.y);
      } else if (active.kind === "subgraph") {
        core.updateSubgraphDrag(point.x, point.y);
      } else {
        core.updateGanttTaskDrag(point.x);
      }
      renderFromCore();
      event.preventDefault();
    } catch (err) {
      const message = err instanceof Error ? err.message : "Failed to update drag";
      setError(message);
    }
  };

  const finishDrag = (pointerId: number) => {
    const core = coreRef.current;
    const active = dragRef.current;
    if (!core || !active || active.pointerId !== pointerId) {
      return;
    }

    try {
      let patch: unknown = null;
      if (active.kind === "node") {
        patch = core.endNodeDrag();
      } else if (active.kind === "edge") {
        patch = core.endEdgeDrag();
      } else if (active.kind === "subgraph") {
        patch = core.endSubgraphDrag();
      } else {
        patch = core.endGanttTaskDrag();
      }
      applyLayoutPatch(patch, onLayoutUpdate, onNodeMove, onEdgeMove);
      renderFromCore();
    } catch (err) {
      const message = err instanceof Error ? err.message : "Failed to finish drag";
      setError(message);
      core.cancelDrag();
    } finally {
      dragRef.current = null;
      onDragStateChange?.(false);
    }
  };

  const handlePointerUp = (event: ReactPointerEvent<HTMLDivElement>) => {
    origin.current = null;
    finishDrag(event.pointerId);
    if ((event.currentTarget as HTMLDivElement).hasPointerCapture(event.pointerId)) {
      (event.currentTarget as HTMLDivElement).releasePointerCapture(event.pointerId);
    }
  };

  const handlePointerCancel = (event: ReactPointerEvent<HTMLDivElement>) => {
    origin.current = null;
    const core = coreRef.current;
    if (core) {
      core.cancelDrag();
      renderFromCore();
    }
    dragRef.current = null;
    onDragStateChange?.(false);
    if ((event.currentTarget as HTMLDivElement).hasPointerCapture(event.pointerId)) {
      (event.currentTarget as HTMLDivElement).releasePointerCapture(event.pointerId);
    }
  };

  const handleWheel = (event: ReactWheelEvent<HTMLDivElement>) => {
    const svg = wrapperRef.current?.querySelector<SVGSVGElement>(".drawing > svg");
    if (!svg) {
      return;
    }
    autoFit.current = false;
    if (event.ctrlKey || event.metaKey) {
      const factor = event.deltaY < 0 ? ZOOM_STEP : 1 / ZOOM_STEP;
      setTransform((prev) => ({
        ...prev,
        scale: Math.min(ZOOM_MAX, Math.max(ZOOM_MIN, prev.scale * factor)),
      }));
      event.preventDefault();
      return;
    }
    setTransform((prev) => ({
      ...prev,
      x: prev.x - event.deltaX,
      y: prev.y - event.deltaY,
    }));
    event.preventDefault();
  };

  if (error) {
    return (
      <div className="diagram-canvas">
        <div className="placeholder">{error}</div>
      </div>
    );
  }

  return (
    <div
      ref={wrapperRef}
      className="diagram-canvas"
      onPointerDown={handlePointerDown}
      onPointerMove={handlePointerMove}
      onPointerUp={handlePointerUp}
      onPointerCancel={handlePointerCancel}
      onWheel={handleWheel}
    >
      <div className="drawing" data-pan={pan}
        style={{
          transform: `translate(${transform.x}px, ${transform.y}px) scale(${transform.scale})`,
          transformOrigin: "center",
          width: "fit-content",
          height: "fit-content",
        }}
        dangerouslySetInnerHTML={{ __html: svgMarkup }}
      />
      {!pan && selectedNodeId && selectedBounds && (
        <>
          {(["up", "right", "down", "left"] as NodeCreateDirection[]).map((direction) => {
            const vertical = direction === "up" || direction === "down";
            const style = vertical
              ? {
                  left: selectedBounds.left + selectedBounds.width / 2 - 11,
                  top: direction === "up" ? selectedBounds.top - 42 : selectedBounds.bottom + 8,
                }
              : {
                  left: direction === "left" ? selectedBounds.left - 42 : selectedBounds.right + 8,
                  top: selectedBounds.top + selectedBounds.height / 2 - 11,
                };
            return (
              <button
                key={direction}
                type="button"
                className={`node-create-arrow ${direction}`}
                data-node-id={selectedNodeId}
                data-direction={direction}
                style={style}
                aria-label={`Create node ${direction}`}
              />
            );
          })}
        </>
      )}
      <div className="tool-controls" onPointerDown={e => e.stopPropagation()}>
        <button title="Select a node or connector" aria-pressed={!pan} onClick={() => setPan(false)}><Icon name="pointer" /></button>
        <button title="Pan from anywhere, including nodes" aria-pressed={pan} onClick={() => setPan(true)}><Icon name="hand" /></button>
        {onAddNode && <button className="add-node" title="Add node" aria-label="Add node"
          disabled={addDisabled} onClick={() => {
            setPan(false);
            autoFit.current = true;
            onAddNode();
          }}><Icon name="plus" />Node</button>}
      </div>
      <div className="zoom-controls" onPointerDown={e => e.stopPropagation()}>
        <button type="button" onClick={zoomOut} title="Zoom out"><Icon name="minus" /></button>
        <button type="button" className="zoom-display" onClick={resetZoom} title="Reset zoom">
          {Math.round(transform.scale * 100)}%
        </button>
        <button type="button" onClick={zoomIn} title="Zoom in"><Icon name="plus" /></button>
        <button title="Fit diagram" onClick={fit}><Icon name="fit" /></button>
      </div>
    </div>
  );
}
