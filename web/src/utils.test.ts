import { describe, expect, it } from 'vitest';
import { classifyRecall, escapeHtml, normalizeTopicKey, recallColor, safeHttpUrl } from './utils';

describe('utils', () => {
  it('escapes HTML meta-characters', () => {
    expect(escapeHtml(`<img src="x" onerror='alert(1)'> & more`)).toBe(
      '&lt;img src=&quot;x&quot; onerror=&#39;alert(1)&#39;&gt; &amp; more',
    );
  });

  it('allows only http and https URLs', () => {
    expect(safeHttpUrl('https://example.com/docs')).toBe('https://example.com/docs');
    expect(safeHttpUrl('http://localhost:7777')).toBe('http://localhost:7777/');
    expect(safeHttpUrl('javascript:alert(1)')).toBe('');
    expect(safeHttpUrl('data:text/html,hi')).toBe('');
  });

  it('classifies recall and picks matching colors', () => {
    expect(classifyRecall(0.85)).toBe('known');
    expect(classifyRecall(0.45)).toBe('fading');
    expect(classifyRecall(0.1)).toBe('gap');
    expect(recallColor(0.85)).toBe('#2ecc71');
    expect(recallColor(0.45)).toBe('#f39c12');
    expect(recallColor(0.1)).toBe('#e74c3c');
  });

  it('normalizes topic keys', () => {
    expect(normalizeTopicKey('  SQLite WAL Mode! ')).toBe('sqlite wal mode');
  });
});
