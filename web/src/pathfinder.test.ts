import { describe, expect, it } from 'vitest';
import { findLearningPath } from './pathfinder';
import type { EdgeItem, NodeItem } from './types';

function makeNode(id: string, recall: number, domain = 'Architecture'): NodeItem {
  return {
    id,
    topic: id,
    kind: 'pattern',
    domain,
    description: '',
    stability: 1,
    difficulty: 5,
    retrievability: recall,
    mastery: 1,
    recall_now: recall,
    classification: recall >= 0.6 ? 'known' : recall >= 0.35 ? 'fading' : 'gap',
    review_count: 1,
    encounter_count: 1,
    last_reviewed: '2026-12-01',
    last_encountered: '2026-12-01',
    created_at: '2026-12-01',
    repo: 'rocky',
  };
}

describe('findLearningPath', () => {
  it('finds shortest path from known anchor to target', () => {
    const nodes = [
      makeNode('known-a', 0.8),
      makeNode('mid-b', 0.3),
      makeNode('target-c', 0.1),
    ];
    const edges: EdgeItem[] = [
      { id: 'e1', source: 'known-a', target: 'mid-b', kind: 'implies', description: '', strength: 0.9 },
      { id: 'e2', source: 'mid-b', target: 'target-c', kind: 'depends_on', description: '', strength: 0.9 },
    ];
    const res = findLearningPath('target-c', nodes, edges);
    expect(res.status).toBe('direct_path');
    expect(res.steps.map((s) => s.node.id)).toEqual(['known-a', 'mid-b', 'target-c']);
  });

  it('reports already_known when target recall >= threshold', () => {
    const nodes = [makeNode('a', 0.75)];
    const res = findLearningPath('a', nodes, []);
    expect(res.status).toBe('already_known');
  });

  it('reports unreachable_gap when no edge connects known anchors', () => {
    const nodes = [makeNode('known-a', 0.85), makeNode('isolated', 0.1)];
    const res = findLearningPath('isolated', nodes, []);
    expect(res.status).toBe('unreachable_gap');
    expect(res.nearestKnown?.id).toBe('known-a');
  });
});
