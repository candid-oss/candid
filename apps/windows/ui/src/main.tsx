import { createRoot } from 'react-dom/client';
import { useCallback, useEffect, useMemo, useState } from 'react';
import { ChevronRight, CircleDot, Search } from 'lucide-react';
import { AboutView } from './AboutView';
import { QuickPanel } from './QuickPanel';
import { ReviewView } from './ReviewView';
import { SettingsView } from './SettingsView';
import { TodayView } from './TodayView';
import { client, clockTime, coreTransport, initialConnection, localDate, refKey,
  type Block, type Evidence, type Language, type Reference, type Today } from './api';
import { createDemoTransport } from './demo';
import { Dialog, IconButton, loadLanguage, loadTheme, ReadState, savePreference, translator,
  type Theme, type Translate, type Turn, useRead } from './ui';
import './style.css';

const pages = [
  { id: 'today', title: '今天' },
  { id: 'review', title: '回看' },
  { id: 'about', title: '关于我' },
  { id: 'settings', title: '设置' },
] as const;
type Page = typeof pages[number]['id'];
type Api = ReturnType<typeof client>;

const sourceLabels = new Map([
  ['mail', '邮件'],
  ['calendar', '日历'],
  ['recording', '录音'],
  ['audio', '录音'],
  ['speech', '录音'],
  ['screen', '屏幕'],
  ['app', '屏幕'],
  ['window', '屏幕'],
  ['mac.desktop', '屏幕'],
  ['ai', 'AI 会话'],
  ['agent', 'AI 会话'],
  ['project_folder', '项目文件夹'],
  ['note', '自述'],
  ['observation', '观察'],
]);

function EvidenceView({ reference, api, t, language }: { reference: Reference; api: Api; t: Translate; language: Language }) {
  const read = useCallback(() => api.context<Evidence>('context_reference', reference), [api, reference]);
  const query = useRead(read);
  if (!query.value) return <ReadState failed={query.failed} retry={query.reload} t={t} />;
  if (query.value.status === 'unavailable') return <p>{t('这条依据已不可查看', 'This evidence is no longer available')}</p>;
  const item = query.value;
  return <div className="evidence">
    {item.source && <p className="secondary">{t(sourceLabels.get(item.source) ?? item.source)} {item.time != null && clockTime(item.time, language)}</p>}
    {item.title && <h3>{item.title}</h3>}
    {item.excerpt && <p>{item.excerpt}</p>}
  </div>;
}

function SearchView({ t, data, choose }: { t: Translate; data: Today | null; choose: (block: Block) => void }) {
  const [query, setQuery] = useState('');
  const normalized = query.trim().toLocaleLowerCase();
  const blocks = data?.activity_blocks?.items ?? [];
  const hits = normalized ? blocks.filter((block) =>
    [block.main, block.sourceLabel].some((text) => text?.toLocaleLowerCase().includes(normalized))) : [];
  return <>
    <input className="search-input" aria-label={t('搜索当天记录', 'Search records for this day')} autoFocus
      placeholder={t('搜索当天记录', 'Search records for this day')} value={query} onChange={(event) => setQuery(event.target.value)} />
    {normalized && (hits.length ? <div className="search-results">
      {hits.map((block) => <button key={block.id} onClick={() => choose(block)}><span>{block.main ?? t('记录片段', 'Activity')}</span><ChevronRight size={16} /></button>)}
    </div> : <p className="secondary">{t('当天没有匹配结果', 'No matching records for this day')}</p>)}
  </>;
}

function App() {
  const [connection, setConnection] = useState(initialConnection);
  const [demoTransport] = useState(createDemoTransport);
  const [language, setLanguage] = useState<Language>(loadLanguage);
  const [theme, setTheme] = useState<Theme>(loadTheme);
  const [page, setPage] = useState<Page>('today');
  const [date, setDate] = useState(localDate);
  const [reviewId, setReviewId] = useState<string | null>(null);
  const [draft, setDraft] = useState('');
  const [turns, setTurns] = useState<Turn[]>([]);
  const [recording, setRecording] = useState(false);
  const [quickOpen, setQuickOpen] = useState(false);
  const [search, setSearch] = useState(false);
  const [reference, setReference] = useState<Reference | null>(null);

  const demo = connection === 'demo';
  const t = useMemo(() => translator(language), [language]);
  const api = useMemo(() => client(demo ? demoTransport : coreTransport, language), [demo, demoTransport, language]);
  const read = useCallback(() => api.context<Today>('today', { date }), [api, date]);
  const day = useRead(read);

  useEffect(() => {
    document.documentElement.lang = language === 'zh' ? 'zh-Hans' : 'en';
    document.documentElement.dataset.theme = theme;
    savePreference('language', language);
    savePreference('theme', theme);
  }, [language, theme]);

  useEffect(() => {
    function shortcuts(event: KeyboardEvent) {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') {
        event.preventDefault();
        setReference(null);
        setSearch((value) => !value);
      } else if ((event.ctrlKey || event.metaKey) && event.shiftKey && event.code === 'Space') {
        event.preventDefault();
        setQuickOpen((value) => !value);
      } else if (event.key === 'Escape' && !search && !reference) {
        setQuickOpen(false);
      }
    }
    window.addEventListener('keydown', shortcuts);
    return () => window.removeEventListener('keydown', shortcuts);
  }, [search, reference]);

  function chooseDate(value: string) {
    setReviewId(null);
    setDate(value);
    setTurns([]);
  }

  function openReview(block: Block) {
    setReviewId(block.id);
    setSearch(false);
    setPage('review');
  }

  function send() {
    if (!demo || !draft.trim()) return;
    const first = day.value?.threads[0];
    const reply = first ? first.title + ' · ' + first.summary : t('这一天还没有可查看的记录', 'There are no records to view for this day');
    setTurns((previous) => [...previous, { question: draft.trim(), answer: reply }]);
    setDraft('');
  }

  return <div className="app-shell">
    <header className="top-bar">
      <nav className="main-nav" aria-label={t('主导航', 'Main navigation')}>
        {pages.map(({ id, title }) => <button key={id} type="button" aria-current={page === id ? 'page' : undefined} onClick={() => setPage(id)}>{t(title)}</button>)}
      </nav>
      <div className="toolbar-actions">
        <IconButton title={t('搜索')} click={() => { setReference(null); setSearch(true); }}><Search /></IconButton>
        <div className="capture-controls">
          <span className="source-label">{demo ? t('合成样例') : t('本地核心', 'Local core')}</span>
          <button className="capture-button" title={!demo ? t('尚未接入 Windows 系统采集', 'Windows system capture is not connected') : undefined}
            disabled={!demo} onClick={() => setRecording(!recording)}><CircleDot className={recording ? 'recording-icon' : ''} size={16} />
            {recording ? t('暂停记录') : t('开始记录')}
          </button>
        </div>
      </div>
    </header>
    {day.failed && !demo && <div className="connection-notice" role="status">
      {t('未能连接本地核心', 'Could not connect to the local core')}
      <button className="text-button" onClick={day.reload}>{t('重试', 'Retry')}</button>
      <button className="text-button" onClick={() => { setConnection('demo'); setTurns([]); }}>{t('打开合成样例', 'Open synthetic sample')}</button>
    </div>}
    {page === 'today' && <TodayView date={date} setDate={chooseDate} data={day.value} failed={day.failed} reload={day.reload}
      api={api} language={language} t={t} openEvidence={setReference} openReview={openReview} composer={{ draft, setDraft, send, turns, demo }} />}
    {page === 'review' && <ReviewView date={date} setDate={chooseDate} data={day.value} failed={day.failed} reload={day.reload}
      selectedId={reviewId} select={setReviewId} language={language} t={t} openEvidence={setReference} />}
    {page === 'about' && <AboutView api={api} t={t} openEvidence={setReference} />}
    {page === 'settings' && <SettingsView api={api} t={t} theme={theme} setTheme={setTheme} language={language} setLanguage={setLanguage} demo={demo} />}
    <QuickPanel demo={demo} open={quickOpen} close={() => setQuickOpen(false)} expand={() => setQuickOpen(true)} recording={recording}
      toggleRecord={() => setRecording(!recording)} draft={draft} setDraft={setDraft} send={send} turns={turns}
      data={day.value} reload={day.reload} api={api} t={t} openEvidence={setReference} />
    {search && <Dialog title={t('搜索')} close={() => setSearch(false)} t={t}><SearchView data={day.value} choose={openReview} t={t} /></Dialog>}
    {reference && <Dialog title={t('查看依据')} close={() => setReference(null)} t={t}>
      <EvidenceView key={refKey(reference)} reference={reference} api={api} t={t} language={language} />
    </Dialog>}
  </div>;
}

createRoot(document.getElementById('root')!).render(<App />);
