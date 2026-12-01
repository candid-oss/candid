import { ChevronDown, ChevronRight } from 'lucide-react';
import { useCallback, useState } from 'react';
import { type Block, type Language, type Loop, type Reference, type Thread, type Today, client, clockTime } from './api';
import { Composer, DateControls, type Translate, type Turn, Turns, ReadState, useRead } from './ui';

type Api = ReturnType<typeof client>;

export function LoopActions({ item, api, reload, t, openEvidence }: {
  item: Loop; api: Api; reload: () => void; t: Translate; openEvidence: (reference: Reference) => void;
}) {
  const [pending, setPending] = useState(false);
  const [error, setError] = useState(false);

  async function decide(state: 'done' | 'cancelled') {
    setPending(true);
    setError(false);
    try { await api.context('loop_state', { id: item.id, state }); reload(); }
    catch { setError(true); }
    finally { setPending(false); }
  }

  return <>
    <div className="row-actions">
      {item.refs[0] && <button className="text-button quiet" onClick={() => openEvidence(item.refs[0])}>{t('查看依据')}</button>}
      <button className="text-button" onClick={() => void decide('done')} disabled={pending}>{t('标为完成')}</button>
      <button className="text-button quiet" onClick={() => void decide('cancelled')} disabled={pending}>{t('放弃')}</button>
    </div>
    {error && <p role="alert">{t('未能更新此事项', 'Could not update this item')}</p>}
  </>;
}

function ThreadRow({ thread, api, openEvidence, t }: {
  thread: Thread; api: Api; openEvidence: (reference: Reference) => void; t: Translate;
}) {
  const [open, setOpen] = useState(false);
  return <div className="thread-group">
    <button className="thread-row" type="button" aria-expanded={open} onClick={() => setOpen(!open)}>
      <span><strong>{thread.title}</strong><span className="row-summary">{thread.summary}</span></span>
      {open ? <ChevronDown /> : <ChevronRight />}
    </button>
    {open && <ThreadDetail api={api} id={thread.id} openEvidence={openEvidence} t={t} />}
  </div>;
}

function ThreadDetail({ api, id, openEvidence, t }: {
  api: Api; id: string; openEvidence: (reference: Reference) => void; t: Translate;
}) {
  const read = useCallback(() => api.context<Thread>('work_thread', { id }), [api, id]);
  const state = useRead(read);
  if (!state.value) return <ReadState failed={state.failed} retry={state.reload} t={t} />;
  return <div className="thread-detail">
    {state.value.detail && <p>{state.value.detail}</p>}
    {state.value.refs[0] && <button className="text-button" onClick={() => openEvidence(state.value!.refs[0])}>{t('查看依据')}</button>}
  </div>;
}

type ComposerProps = {
  draft: string; setDraft: (value: string) => void; send: () => void; turns: Turn[]; demo: boolean;
};
export function TodayView({ date, setDate, data, failed, reload, api, language, t, openEvidence, openReview, composer }: {
  date: string; setDate: (date: string) => void; data: Today | null; failed: boolean; reload: () => void;
  api: Api; language: Language; t: Translate; openEvidence: (reference: Reference) => void;
  openReview: (block: Block) => void; composer: ComposerProps;
}) {
  const [conversation, setConversation] = useState(true);

  const noContent = data && !data.now?.thread && !data.waiting_on_you?.length && !data.near_meetings?.length &&
    !data.threads.length && !data.activity_blocks?.items.length && !data.review;
  return <main className="today page-content">
    <div className="today-heading">
      <h1>{t('今天')}</h1>
      <div><DateControls date={date} change={setDate} t={t} />
        <button className="soft-button" onClick={() => setConversation(!conversation)} aria-expanded={conversation}>
          {t('对话')} <ChevronDown size={16} className={conversation ? '' : 'folded'} />
        </button>
      </div>
    </div>
    {!data ? <ReadState failed={failed} retry={reload} t={t} /> : <>
      {(data.now || data.near_meetings) && <div className="today-groups">
        <section aria-label={t('此刻')}>
          <h2>{t('此刻')}</h2>
          {data.now?.thread
            ? <ThreadRow thread={data.now.thread} api={api} openEvidence={openEvidence} t={t} />
            : <p className="secondary">{t('暂无进行中的事', 'Nothing in progress')}</p>}
        </section>
        <section aria-label={t('等你')}>
          <h2>{t('等你')}</h2>
          {data.waiting_on_you?.length ? data.waiting_on_you.map((item) => <div className="waiting-item" key={item.id}>
            <strong>{item.what}</strong>
            {item.due !== null && <p className="secondary">{clockTime(item.due, language)}</p>}
            <LoopActions item={item} api={api} reload={reload} t={t} openEvidence={openEvidence} />
          </div>) : <p className="secondary">{t('没有待处理的事', 'Nothing waiting on you')}</p>}
        </section>
        <section aria-label={t('临近的会')}>
          <h2>{t('临近的会')}</h2>
          {data.near_meetings?.length ? data.near_meetings.map((meeting) => <div className="meeting" key={meeting.id}>
            <span className="secondary">{clockTime(meeting.start, language)}</span><strong>{meeting.title}</strong>
          </div>) : <p className="secondary">{t('暂无会议', 'No upcoming meetings')}</p>}
        </section>
      </div>}
      {!!data.threads.length && <section className="today-threads">
        <h2>{t('当天的事')}</h2>
        {data.threads.map((thread) => <ThreadRow key={thread.id} thread={thread} api={api} openEvidence={openEvidence} t={t} />)}
      </section>}
      {data.review && <section className="today-threads"><h2>{t('当天回顾', 'Daily Review')}</h2><p>{data.review}</p></section>}
      {data.activity_blocks?.items.length ? <details className="active-threads">
        <summary><ChevronRight size={17} />{t('查看记录', 'View Records')}</summary>
        {data.activity_blocks.items.map((block) => <button key={block.id} className="text-button" onClick={() => openReview(block)}>
          <span className="secondary">{clockTime(block.start, language)}</span> {block.main ?? t('记录片段', 'Activity')}
        </button>)}
      </details> : null}
      {noContent && <p className="read-state">{t('这一天还没有可查看的记录', 'There are no records to view for this day')}</p>}
    </>}
    {conversation && <div className="today-conversation">
      {composer.turns.length > 0 && <Turns turns={composer.turns} t={t} />}
      <Composer t={t} disabled={!composer.demo} draft={composer.draft} setDraft={composer.setDraft} send={composer.send}
        context={language === 'zh' ? '问 ' + date + ' 的记录' : 'Ask about ' + date} />
    </div>}
  </main>;
}
