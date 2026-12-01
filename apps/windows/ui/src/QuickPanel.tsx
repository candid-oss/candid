import { CircleDot, Mic, Pause, Play, X } from 'lucide-react';
import { useCallback, useState } from 'react';
import { client, type Attention, type Page, type Reference, type Today } from './api';
import { LoopActions } from './TodayView';
import { Composer, IconButton, ReadState, type Translate, type Turn, Turns, useRead } from './ui';

type Api = ReturnType<typeof client>;

function Prompts({ api, t, openEvidence }: { api: Api; t: Translate; openEvidence: (reference: Reference) => void }) {
  const read = useCallback(() => api.context<Page<Attention>>('attention'), [api]);
  const query = useRead(read);
  const [failed, setFailed] = useState(false);
  const [busy, setBusy] = useState(false);

  async function answer(id: string, version: number, choice: string) {
    setBusy(true);
    setFailed(false);
    try { await api.context('answer', { question: id, version, choice }); query.reload(); }
    catch { setFailed(true); }
    finally { setBusy(false); }
  }

  if (!query.value) return <ReadState failed={query.failed} retry={query.reload} t={t} />;
  return query.value.items.length ? <div className="prompts">
    {query.value.items.map((item) => <div key={item.id}>
      <p>{item.text}</p>
      {item.refs[0] && <button className="text-button" onClick={() => openEvidence(item.refs[0])}>{t('查看依据')}</button>}
      {item.question_version != null && item.options?.map((option) => <button key={option.id} className="soft-button" disabled={busy}
        onClick={() => void answer(item.id, item.question_version!, option.id)}>{option.label}</button>)}
    </div>)}
    {failed && <p role="alert">{t('未能保存更改', 'Could not save changes')}</p>}
  </div> : <p className="secondary">{t('暂时没有提醒', 'No prompts for now')}</p>;
}

export function QuickPanel({ demo, open, close, expand, recording, toggleRecord, draft, setDraft, send, turns, data, reload, api, t, openEvidence }: {
  demo: boolean; open: boolean; close: () => void; expand: () => void; recording: boolean; toggleRecord: () => void;
  draft: string; setDraft: (value: string) => void; send: () => void; turns: Turn[]; data: Today | null; api: Api;
  reload: () => void; t: Translate; openEvidence: (reference: Reference) => void;
}) {
  const waiting = data?.waiting_on_you?.[0];
  return <div className="floating">
    {open && <aside className="quick-panel" aria-label={t('悬浮球', 'Quick panel')}>
      <header className="quick-header">
        <span>{recording ? <CircleDot size={16} /> : <Pause size={16} />}{recording ? t('录制演示中', 'Recording preview')
          : demo ? t('已暂停', 'Paused') : t('未开始记录', 'Not recording')}</span>
        <button className="text-button quiet" disabled={!demo} onClick={toggleRecord}>
          {recording ? <Pause size={15} /> : <Play size={15} />}{recording ? t('暂停记录') : t('开始记录')}
        </button>
        <IconButton title={t('关闭', 'Close')} click={close}><X /></IconButton>
      </header>
      <Composer t={t} compact disabled={!demo} draft={draft} setDraft={setDraft} send={send} />
      {turns.length
        ? <Turns turns={turns.slice(-1)} t={t} />
        : data?.now?.thread && <div className="quick-context">
          <strong>{data.now.thread.title}</strong>
          {waiting ? <>
            <p>{waiting.what}</p><LoopActions item={waiting} api={api} reload={reload} t={t} openEvidence={openEvidence} />
          </> : data.now.thread.refs[0] && <button className="text-button quiet" onClick={() => openEvidence(data.now!.thread!.refs[0])}>{t('查看依据')}</button>}
        </div>}
      <details className="quick-reminders">
        <summary>{t('提醒', 'Prompts')}</summary>
        <Prompts api={api} t={t} openEvidence={openEvidence} />
      </details>
    </aside>}
    <button className="floating-button" type="button" aria-label={open ? t('收起悬浮球', 'Close quick panel') : t('显示悬浮球', 'Show quick panel')}
      aria-expanded={open} onClick={open ? close : expand}>{open ? <Mic size={21} /> : <CircleDot size={24} />}</button>
  </div>;
}
