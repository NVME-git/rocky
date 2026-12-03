import type { RecallClass } from './types';

export function escapeHtml(str: unknown): string {
  return String(str ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

export function safeHttpUrl(url: unknown): string {
  const raw = String(url ?? '').trim();
  if (!raw) return '';
  try {
    const parsed = new URL(raw);
    if (parsed.protocol === 'http:' || parsed.protocol === 'https:') {
      return parsed.toString();
    }
  } catch {
    return '';
  }
  return '';
}

export function classifyRecall(recall: number): RecallClass {
  if (recall >= 0.6) return 'known';
  if (recall >= 0.35) return 'fading';
  return 'gap';
}

export function recallColor(recall: number): string {
  if (recall >= 0.6) return '#2ecc71';
  if (recall >= 0.35) return '#f39c12';
  return '#e74c3c';
}

export function normalizeTopicKey(s: string): string {
  return s.trim().toLowerCase().replace(/[^a-z0-9]+/g, ' ').trim();
}
