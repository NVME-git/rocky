import type { EdgeItem, NodeItem } from './types';

export interface PathStep {
  node: NodeItem;
  viaEdgeKind?: string;
}

export interface PathfinderResult {
  status: 'already_known' | 'direct_path' | 'no_known_anchor' | 'unreachable_gap';
  steps: PathStep[];
  nearestKnown?: NodeItem;
}

/**
 * Computes a shortest learning path from any known topic (recall >= knownThreshold)
 * to `targetId` across non-taxonomy edges in the PKG.
 */
export function findLearningPath(
  targetId: string,
  nodes: NodeItem[],
  edges: EdgeItem[],
  knownThreshold = 0.6,
): PathfinderResult {
  const byId = new Map<string, NodeItem>();
  for (const n of nodes) {
    if (n.kind !== 'domain' && n.kind !== 'user') {
      byId.set(n.id, n);
    }
  }

  const target = byId.get(targetId);
  if (!target) {
    return { status: 'unreachable_gap', steps: [] };
  }
  if ((target.recall_now ?? 0) >= knownThreshold) {
    return { status: 'already_known', steps: [{ node: target }] };
  }

  const knownNodes = Array.from(byId.values()).filter(
    (n) => (n.recall_now ?? 0) >= knownThreshold,
  );
  if (knownNodes.length === 0) {
    return { status: 'no_known_anchor', steps: [{ node: target }] };
  }

  // Undirected adjacency between topic nodes
  const adj = new Map<string, Array<{ neighbor: string; kind: string }>>();
  for (const e of edges) {
    if (e.kind === 'part_of') continue;
    if (!byId.has(e.source) || !byId.has(e.target)) continue;
    if (!adj.has(e.source)) adj.set(e.source, []);
    if (!adj.has(e.target)) adj.set(e.target, []);
    adj.get(e.source)!.push({ neighbor: e.target, kind: e.kind });
    adj.get(e.target)!.push({ neighbor: e.source, kind: e.kind });
  }

  // Multi-source BFS from all known anchors toward targetId
  const queue: string[] = [];
  const parent = new Map<string, { prev: string | null; viaKind?: string }>();
  for (const k of knownNodes) {
    queue.push(k.id);
    parent.set(k.id, { prev: null });
  }

  let found = false;
  let head = 0;
  while (head < queue.length) {
    const cur = queue[head++];
    if (cur === targetId) {
      found = true;
      break;
    }
    for (const { neighbor, kind } of adj.get(cur) ?? []) {
      if (!parent.has(neighbor)) {
        parent.set(neighbor, { prev: cur, viaKind: kind });
        queue.push(neighbor);
      }
    }
  }

  if (!found) {
    const sameDomainKnown = knownNodes
      .filter((k) => k.domain === target.domain)
      .sort((a, b) => (b.recall_now ?? 0) - (a.recall_now ?? 0))[0];
    return {
      status: 'unreachable_gap',
      steps: [{ node: target }],
      nearestKnown: sameDomainKnown ?? knownNodes[0],
    };
  }

  const steps: PathStep[] = [];
  let cur: string | null = targetId;
  while (cur) {
    const node = byId.get(cur)!;
    const p = parent.get(cur)!;
    steps.push({ node, viaEdgeKind: p.viaKind });
    cur = p.prev;
  }
  steps.reverse();
  return { status: 'direct_path', steps };
}
