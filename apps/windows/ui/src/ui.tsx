import { ChevronLeft, ChevronRight, Send, X } from 'lucide-react';
import { type ReactNode, useCallback, useEffect, useRef, useState } from 'react';
import macEnglish from '../../../macos/Resources/Localizable.en.json';
import { localDate, visitDate, type Language } from './api';

export type Translate = (key: string, english?: string) => string;
const english: Record<string, string> = macEnglish;

export function translator(language: Language): Translate {
  return (key, fallback) => language === 'zh' ? key : english[key] ?? fallback ?? key;
}

export type Theme = 'system' | 'light' | 'dark';
function loadPreference<T extends string>(name: string, values: readonly T[], fallback: T): T {
  try {
    const value = window.localStorage.getItem(name);
    return values.find((candidate) => candidate === value) ?? fallback;
  } catch { return fallback; }
}

export function loadLanguage(): Language {
  return loadPreference('candid.windows.language', ['zh', 'en'], 'zh');
}

export function loadTheme(): Theme {
  return loadPreference('candid.windows.theme', ['system', 'light', 'dark'], 'system');
}

export function savePreference(name: string, value: string) {
  try { window.localStorage.setItem('candid.windows.' + name, value); } catch { /* Private windows can deny storage. */ }
}

export function useRead<T>(read: () => Promise<T>) {
  const [query, setQuery] = useState<{ value: T | null; failed: boolean }>({ value: null, failed: false });
  const previousRead = useRef(read);
  const [revision, setRevision] = useState(0);
  const reload = useCallback(() => setRevision((value) => value + 1), []);

  useEffect(() => {
    let current = true;
    if (previousRead.current !== read) {
      previousRead.current = read;
      setQuery({ value: null, failed: false });
    }
    read().then(
      (value) => { if (current) setQuery({ value, failed: false }); },
      () => { if (current) setQuery({ value: null, failed: true }); },
    );
    return () => { current = false; };
  }, [read, revision]);

  return { ...query, reload };
}

export function ReadState({ failed, retry, t }: { failed: boolean; retry: () => void; t: Translate }) {
  return failed
    ? <div className="read-state" role="alert"><span>{t('无法读取数据', 'Could not load this view')}</span> <button className="text-button" onClick={retry}>{t('重试', 'Retry')}</button></div>
    : <p className="read-state" role="status">{t('正在加载…', 'Loading…')}</p>;
}

export function IconButton({ title, children, click, disabled }: {
  title: string; children: ReactNode; click: () => void; disabled?: boolean;
}) {
  return <button className="icon-button" type="button" aria-label={title} title={title} onClick={click} disabled={disabled}>{children}</button>;
}

export function DateControls({ date, change, t }: { date: string; change: (value: string) => void; t: Translate }) {
  const currentDate = localDate();
  return <div className="date-controls">
    <IconButton title={t('前一天', 'Previous day')} click={() => change(localDate(visitDate(date, -1)))}><ChevronLeft /></IconButton>
    <input type="date" aria-label={t('日期', 'Date')} max={currentDate} value={date}
      onChange={(event) => { if (event.target.value && event.target.value <= currentDate) change(event.target.value); }} />
    <IconButton title={t('后一天', 'Next day')} click={() => change(localDate(visitDate(date, 1)))} disabled={date >= currentDate}><ChevronRight /></IconButton>
  </div>;
}

export interface Turn { question: string; answer: string }

export function Composer({ t, disabled, compact, draft, setDraft, send, context }: {
  t: Translate; disabled: boolean; compact?: boolean; draft: string; setDraft: (value: string) => void;
  send: () => void; context?: string;
}) {
  const placeholder = disabled ? t('问答尚未接入', 'Ask is not connected') : t('问 Candid…', 'Ask Candid…');
  return <form className={'composer' + (compact ? ' compact-composer' : '')} onSubmit={(event) => { event.preventDefault(); send(); }}>
    {compact
      ? <input aria-label={placeholder} placeholder={placeholder} value={draft} disabled={disabled} onChange={(event) => setDraft(event.target.value)} />
      : <textarea aria-label={placeholder} placeholder={placeholder} value={draft} disabled={disabled} rows={2} onChange={(event) => setDraft(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing && !disabled) {
              event.preventDefault();
              send();
            }
          }} />}
    {compact
      ? <button className="icon-button" aria-label={t('发送')} disabled={disabled || !draft.trim()}><Send size={17} /></button>
      : <div className="composer-actions"><span>{context}</span><button className="soft-button" disabled={disabled || !draft.trim()}>{t('发送')}</button></div>}
  </form>;
}

export function Turns({ turns, t }: { turns: Turn[]; t: Translate }) {
  return <div className="turns">{turns.map((turn, index) => <article className="turn" key={index}>
    <p className="question">{turn.question}</p>
    <div><small>{t('合成回复', 'Sample reply')}</small><p>{turn.answer}</p></div>
  </article>)}</div>;
}

export function Dialog({ title, close, children, t }: { title: string; close: () => void; children: ReactNode; t: Translate }) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => { dialog.current?.showModal(); }, []);
  return <dialog ref={dialog} aria-labelledby="dialog-title" onCancel={(event) => { event.preventDefault(); close(); }} onClick={(event) => {
    if (event.target === event.currentTarget) close();
  }}>
    <div className="dialog-content">
      <header><h2 id="dialog-title">{title}</h2><IconButton title={t('关闭', 'Close')} click={close}><X /></IconButton></header>
      {children}
    </div>
  </dialog>;
}
