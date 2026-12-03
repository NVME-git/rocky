export type RecallClass = 'known' | 'fading' | 'gap';

export interface ReviewItem {
  date: string;
  question: string;
  answer: string;
  feedback: string;
  score: number;
}

export interface QuestionBankItem {
  question: string;
  answer: string;
  clue?: string;
}

export interface NodeItem {
  id: string;
  topic: string;
  kind: string;
  domain: string;
  description: string;
  stability: number;
  difficulty: number;
  retrievability: number;
  mastery: number;
  recall_now: number;
  classification: RecallClass;
  in_grace_period?: boolean;
  review_count: number;
  encounter_count: number;
  last_reviewed: string;
  last_encountered: string;
  created_at: string;
  repo: string;
  repos?: string[];
  canonical_question?: string;
  canonical_answer?: string;
  canonical_clue?: string;
  question_bank?: QuestionBankItem[];
  question_count?: number;
  reviews?: ReviewItem[];
  x?: number;
  y?: number;
  bobPhase?: number;
  bobAmp?: number;
}

export interface EdgeItem {
  id: string;
  source: string;
  target: string;
  kind: string;
  description: string;
  strength: number;
}

export interface DomainHealthItem {
  domain: string;
  count: number;
  avg_recall: number;
  known: number;
  fading: number;
  gap: number;
}

export interface IqSnapshot {
  date: string;
  rocky_iq: number;
  prompt_iq: number | null;
}

export interface AtlasData {
  nodes: NodeItem[];
  edges: EdgeItem[];
  projects: Record<string, {
    topicCount: number;
    domains: Record<string, number>;
    health: { known: number; fading: number; gap: number };
  }>;
  repo_summaries: Record<string, string>;
  domain_health: DomainHealthItem[];
  due_for_review: Array<Record<string, unknown>>;
  recently_added: Array<Record<string, unknown>>;
  rocky_iq: number;
  rocky_iq_delta: number;
  rocky_days: number;
  rocky_streak: number;
  iq_history: IqSnapshot[];
  prompt_iq: number | null;
  prompt_iq_delta: number;
  prompt_iq_sampled: number;
  prompt_iq_last_rescored: string | null;
}
