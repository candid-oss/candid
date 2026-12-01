import { invoke, isTauri } from '@tauri-apps/api/core';

export type Language = 'zh' | 'en';
export type Audience = 'self' | 'local_ai' | 'external';

export interface Reference {
  id: string;
  kind: string;
  revision: number;
  revision_fingerprint?: string | null;
  span?: { start: number; end: number; unit?: string; field?: string; chunk_ord?: number } | null;
}
export interface Evidence {
  status: 'available' | 'unavailable';
  title?: string | null;
  excerpt?: string | null;
  source?: string | null;
  time?: number | null;
}
export interface Block {
  id: string;
  start: number;
  end: number;
  main: string | null;
  refs: Reference[];
  preview?: 'document' | 'web' | 'message' | 'audio';
  sourceLabel?: string;
}
export interface Thread {
  id: string;
  title: string;
  summary: string;
  detail?: string | null;
  blocks?: Block[] | null;
  refs: Reference[];
}
export interface Loop {
  id: string;
  what: string;
  due: number | null;
  refs: Reference[];
}
export interface Schedule {
  id: string;
  title: string;
  start: number;
  end?: number | null;
  briefing?: string | null;
  refs: Reference[];
}
export interface Gap {
  id: string;
  reason_code: string;
  filled: boolean;
}
export interface Today {
  date: string;
  now: { thread: Thread | null } | null;
  waiting_on_you: Loop[] | null;
  near_meetings: Schedule[] | null;
  schedule: Schedule[];
  threads: Thread[];
  gaps: Gap[];
  review: string | null;
  review_refs?: Reference[];
  activity_blocks?: Page<Block>;
}
export interface Page<T> { items: T[]; next_cursor: string | null }
export interface Entry {
  id: string;
  question: string;
  line: string;
  paragraph?: string | null;
  audience: Audience;
  refs?: Reference[];
}
export interface Attention {
  id: string;
  kind: string;
  text: string;
  refs: Reference[];
  question_version?: number | null;
  options?: { id: string; label: string }[] | null;
}
export interface Profile { text: string; preview: string | null }
export interface LocalRequest {
  path: '/local/context' | '/local/workflows';
  method: 'GET' | 'POST';
  body?: object;
}
export interface LocalResponse { status: number; body: unknown }
export type Transport = (request: LocalRequest, language: Language) => Promise<LocalResponse>;
export type Connection = 'demo' | 'core' | 'tauri';

export function initialConnection(): Connection {
  if (isTauri()) return 'tauri';
  return new URLSearchParams(window.location.search).get('core') === '1' ? 'core' : 'demo';
}

export const coreTransport: Transport = async (request) => {
  if (isTauri()) return invoke<LocalResponse>('local_request', { request });
  const response = await fetch('/__candid_preview', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(request),
  });
  if (!response.ok || !response.headers.get('Content-Type')?.includes('application/json')) {
    throw Error('preview transport unavailable');
  }
  return response.json();
};

export function client(transport: Transport, language: Language) {
  async function post<T>(path: LocalRequest['path'], body: object): Promise<T> {
    const response = await transport({ path, method: 'POST', body }, language);
    if (response.status < 200 || response.status >= 300) throw Error('Candid request failed');
    return response.body as T;
  }
  const context = <T>(action: string, args: object = {}) => post<T>('/local/context', { action, ...args });
  const workflows = <T>(action: string, args: object = {}) => post<T>('/local/workflows', { action, ...args });
  return { context, workflows };
}

export function localDate(date = new Date()): string {
  return [date.getFullYear(), date.getMonth() + 1, date.getDate()].map((part) => String(part).padStart(2, '0')).join('-');
}

export function visitDate(value: string, delta = 0): Date {
  const [year, month, day] = value.split('-').map(Number);
  return new Date(year, month - 1, day + delta, 12);
}

export function clockTime(value: number, language: Language): string {
  return new Intl.DateTimeFormat(language === 'en' ? 'en-US' : 'zh-CN', {
    hour: '2-digit', minute: '2-digit', hour12: false,
  }).format(value);
}

export function recordDate(value: string, language: Language): string {
  return new Intl.DateTimeFormat(language === 'en' ? 'en-US' : 'zh-CN', {
    month: 'long', day: 'numeric', weekday: 'short',
  }).format(visitDate(value));
}

export function refKey(ref: Reference) {
  return JSON.stringify([ref.kind, ref.id, ref.revision, ref.revision_fingerprint, ref.span]);
}
