import { ChevronRight } from 'lucide-react';
import { useCallback, useState } from 'react';
import { client, type Audience, type Entry, type Page, type Profile, type Reference } from './api';
import { Dialog, ReadState, type Translate, useRead } from './ui';

const audiences: readonly { id: Audience; zh: string; en: string }[] = [
  { id: 'self', zh: '仅自己', en: 'Only Me' },
  { id: 'local_ai', zh: '我的本机 AI', en: 'My Local AI' },
  { id: 'external', zh: '可分享给外部 AI', en: 'External AI' },
];

type Api = ReturnType<typeof client>;

function EntryRow({ entry, api, t, refresh, openEvidence }: {
  entry: Entry; api: Api; t: Translate; refresh: () => void; openEvidence: (ref: Reference) => void;
}) {
  const [expanded, setExpanded] = useState(false);
  const [draft, setDraft] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);

  async function change(action: string, args: object) {
    setBusy(true);
    setError(false);
    try { await api.context(action, { target: entry.id, ...args }); setDraft(null); refresh(); }
    catch { setError(true); }
    finally { setBusy(false); }
  }

  const scope = audiences.find(({ id }) => id === entry.audience);
  return <section className="entry">
    <button className="entry-heading" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
      <ChevronRight size={17} className={expanded ? 'expanded' : ''} />
      <strong>{entry.question}</strong>
      {scope && <span className="secondary">{t(scope.zh, scope.en)}</span>}
    </button>
    <p>{entry.line}</p>
    {expanded && <div className="entry-details">
      {entry.paragraph && <p className="secondary">{entry.paragraph}</p>}
      <div className="row-actions">
        {!!entry.refs?.length && <button className="text-button" onClick={() => openEvidence(entry.refs![0])}>{t('查看依据')}</button>}
        <button className="text-button" onClick={() => setDraft(entry.line)}>{t('纠正', 'Correct')}</button>
        <label className="scope-control">{t('范围')} <select aria-label={t('范围')} value={entry.audience} disabled={busy}
          onChange={(event) => void change('audience', { level: event.target.value })}>
          {audiences.map(({ id, zh, en }) => <option value={id} key={id}>{t(zh, en)}</option>)}
        </select></label>
      </div>
      {draft !== null && <form className="edit-entry" onSubmit={(event) => { event.preventDefault(); if (draft.trim()) void change('correct', { text: draft.trim() }); }}>
        <label>{t('纠正', 'Correct')}<textarea value={draft} onChange={(event) => setDraft(event.target.value)} /></label>
        <div className="row-actions">
          <button type="button" className="text-button" onClick={() => setDraft(null)}>{t('取消', 'Cancel')}</button>
          <button className="soft-button" disabled={busy || !draft.trim()}>{t('保存')}</button>
        </div>
      </form>}
      {error && <p role="alert">{t('未能保存更改', 'Could not save changes')}</p>}
    </div>}
  </section>;
}

function Collaboration({ api, t }: { api: Api; t: Translate }) {
  const read = useCallback(() => api.context<Profile>('collaboration_profile'), [api]);
  const query = useRead(read);
  if (!query.value) return <ReadState failed={query.failed} retry={query.reload} t={t} />;
  const text = query.value.preview || query.value.text;
  return <p>{text || t('暂无协作说明', 'No collaboration brief yet')}</p>;
}

export function AboutView({ api, t, openEvidence }: { api: Api; t: Translate; openEvidence: (ref: Reference) => void }) {
  const [dialog, setDialog] = useState<'note' | 'collaboration' | null>(null);
  const [note, setNote] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  const read = useCallback(() => api.context<Page<Entry>>('about_me', { level: 'evidence' }), [api]);
  const query = useRead(read);

  async function save() {
    setBusy(true);
    setError(false);
    try {
      await api.context('note', { content: note.trim(), kind: 'statement' });
      setNote('');
      setDialog(null);
      query.reload();
    } catch { setError(true); }
    finally { setBusy(false); }
  }

  return <main className="about page-content">
    <div className="page-heading">
      <h1>{t('关于我')}</h1>
      <div className="row-actions">
        <button className="text-button quiet" onClick={() => setDialog('collaboration')}>{t('和我协作')}</button>
        <button className="text-button quiet" onClick={() => { setError(false); setDialog('note'); }}>{t('记一笔')}</button>
      </div>
    </div>
    {query.value
      ? query.value.items.length
        ? query.value.items.map((entry) => <EntryRow entry={entry} api={api} t={t} key={entry.id} refresh={query.reload} openEvidence={openEvidence} />)
        : <p className="read-state">{t('还没有可查看的认识', 'No insights yet')}</p>
      : <ReadState failed={query.failed} retry={query.reload} t={t} />}
    {dialog === 'collaboration' && <Dialog close={() => setDialog(null)} title={t('和我协作')} t={t}><Collaboration api={api} t={t} /></Dialog>}
    {dialog === 'note' && <Dialog close={() => setDialog(null)} title={t('记一笔')} t={t}>
      <form onSubmit={(event) => { event.preventDefault(); if (note.trim()) void save(); }}>
        <textarea className="dialog-textarea" autoFocus value={note} onChange={(event) => setNote(event.target.value)} aria-label={t('记一笔')} />
        {error && <p role="alert">{t('未能保存更改', 'Could not save changes')}</p>}
        <button className="soft-button" disabled={busy || !note.trim()}>{t('保存')}</button>
      </form>
    </Dialog>}
  </main>;
}
