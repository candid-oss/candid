import { AudioLines, FileText, Globe, ImageOff, MessageSquare, Minus, Monitor, Pause, Play, Plus } from 'lucide-react';
import { useEffect, useState } from 'react';
import { type Block, type Language, type Reference, type Today, clockTime, recordDate } from './api';
import { DateControls, IconButton, ReadState, type Translate } from './ui';

function Preview({ block, t }: { block: Block; t: Translate }) {
  if (!block.preview) return <div className="review-stage missing-preview"><ImageOff size={36} /><span>{t('没有截图')}</span></div>;
  const PreviewIcon = block.preview === 'web' ? Globe : block.preview === 'message' ? MessageSquare
    : block.preview === 'audio' ? AudioLines : FileText;
  return <div className={'review-stage preview-' + block.preview}>
    <div className="preview-window" aria-hidden="true">
      <div className="preview-chrome"><span /><span /><span /><span /></div>
      <div className="preview-shell">
        <div className="preview-sidebar"><i /><i /><i /><i /></div>
        <div className="preview-body">
          <PreviewIcon size={21} /><strong>{block.main}</strong>
          <div className="preview-paper"><div /><div /><div /></div>
          <div className="preview-lines"><i /><i /><i /></div>
        </div>
      </div>
    </div>
  </div>;
}

function Timeline({ blocks, index, select, language, t }: {
  blocks: Block[]; index: number; select: (index: number) => void; language: Language; t: Translate;
}) {
  const [playing, setPlaying] = useState(false);
  const [zoom, setZoom] = useState(1);
  const first = blocks[0].start;
  const last = Math.max(first + 1, ...blocks.map((block) => block.end));
  const span = last - first;
  const position = (time: number) => Math.min(99, Math.max(0, (time - first) * 100 / span));
  const steps = Array.from({ length: 7 }, (_, step) => first + (span * step / 6));
  const selected = blocks[index];

  useEffect(() => {
    if (!playing || index + 1 >= blocks.length) return;
    const timer = window.setTimeout(() => {
      select(index + 1);
      if (index + 2 >= blocks.length) setPlaying(false);
    }, 1400);
    return () => window.clearTimeout(timer);
  }, [playing, index, blocks.length, select]);

  function toggle() {
    if (playing) setPlaying(false);
    else {
      if (index + 1 === blocks.length) select(0);
      setPlaying(blocks.length > 1);
    }
  }

  const lanes = [
    { label: t('屏幕'), icon: Monitor, kind: 'screen', filter: (_block: Block) => true },
    { label: t('截图'), icon: FileText, kind: 'image', filter: (block: Block) => !!block.preview && block.preview !== 'audio' },
    { label: 'AI', icon: MessageSquare, kind: 'ai', filter: (block: Block) => block.preview === 'message' },
    { label: t('录音'), icon: AudioLines, kind: 'audio', filter: (block: Block) => block.preview === 'audio' },
  ];
  return <div className="timeline">
    <div className="timeline-controls">
      <IconButton title={playing ? t('暂停', 'Pause') : t('播放', 'Play')} click={toggle} disabled={blocks.length < 2}>
        {playing ? <Pause /> : <Play />}
      </IconButton>
      <strong aria-live="polite">{clockTime(selected.start, language)}</strong>
      <div>
        <IconButton title={t('缩小时间线', 'Zoom out timeline')} disabled={zoom === 1} click={() => setZoom(zoom - 0.5)}><Minus /></IconButton>
        <IconButton title={t('放大时间线', 'Zoom in timeline')} disabled={zoom === 2} click={() => setZoom(zoom + 0.5)}><Plus /></IconButton>
      </div>
    </div>
    <div className="timeline-ruler">
      <div className="lane-labels">{lanes.map(({ icon: Icon, label }) => <div key={label}><Icon size={14} />{label}</div>)}</div>
      <div className="timeline-scroll">
        <div className="timeline-scale" style={{ width: zoom * 100 + '%' }}>
          <div className="playhead" style={{ left: position(selected.start) + '%' }} />
          {lanes.map((lane) => <div className={'lane ' + lane.kind} key={lane.label}>
            {blocks.map((block, item) => lane.filter(block) && <button key={block.id} type="button"
              className={'moment ' + (item === index ? 'selected' : '')} aria-pressed={item === index}
              aria-label={clockTime(block.start, language) + ' ' + (block.main ?? t('记录片段', 'Activity'))}
              title={block.main ?? t('记录片段', 'Activity')} onClick={() => select(item)}
              style={{ left: position(block.start) + '%', width: Math.max(2, (block.end - block.start) * 100 / span) + '%' }}>
              {lane.kind === 'screen' ? <span>{block.sourceLabel ?? block.main}</span> : <lane.icon size={13} />}
            </button>)}
          </div>)}
          <div className="time-axis">{steps.map((step, tick) => <span key={tick}>{clockTime(step, language)}</span>)}</div>
        </div>
      </div>
    </div>
  </div>;
}

export function ReviewView({ date, setDate, data, failed, reload, selectedId, select, language, t, openEvidence }: {
  date: string; setDate: (date: string) => void; data: Today | null; failed: boolean; reload: () => void;
  selectedId: string | null; select: (id: string) => void; language: Language; t: Translate;
  openEvidence: (reference: Reference) => void;
}) {
  const [view, setView] = useState<'episodes' | 'rhythm'>('episodes');
  const blocks = data?.activity_blocks?.items ?? [];
  const index = Math.max(0, blocks.findIndex((block) => block.id === selectedId));
  const selected = blocks[index];
  const selectAt = (it: number) => select(blocks[it].id);
  return <main className="review page-content">
    <div className="review-heading">
      <div>
        <div className="review-date"><h1>{recordDate(date, language)}</h1><DateControls date={date} change={setDate} t={t} /></div>
        {data && <p className="secondary">{language === 'zh' ? blocks.length + ' 个记录片段' : blocks.length + ' activity records'}</p>}
      </div>
      <div className="segments" role="group" aria-label={t('回看')}>
        <button aria-pressed={view === 'episodes'} onClick={() => setView('episodes')}>{t('片段')}</button>
        <button aria-pressed={view === 'rhythm'} onClick={() => setView('rhythm')}>{t('节律')}</button>
      </div>
    </div>
    {!data ? <ReadState failed={failed} retry={reload} t={t} /> :
      !selected ? <p className="read-state">{t('这一天还没有可查看的记录', 'There are no records to view for this day')}</p> : <>
        {view === 'episodes' ? <div className="review-detail">
          <div className="review-caption">
            <p className="secondary">{selected.sourceLabel ?? t('记录片段', 'Activity')}</p>
            <h2>{selected.main ?? t('记录片段', 'Activity')}</h2>
            <p className="secondary">{clockTime(selected.start, language)} – {clockTime(selected.end, language)}</p>
            {selected.refs.length > 0 && <button className="text-button evidence-link" onClick={() => openEvidence(selected.refs[0])}><FileText size={16} /> {t('查看依据')}</button>}
          </div>
          <Preview block={selected} t={t} />
        </div> : <div className="rhythm">
          {blocks.map((block, item) => <button className="rhythm-row" key={block.id} aria-pressed={index === item} onClick={() => { selectAt(item); setView('episodes'); }}>
            <span className="secondary">{clockTime(block.start, language)}</span><strong>{block.main ?? t('记录片段', 'Activity')}</strong>
          </button>)}
        </div>}
        <Timeline key={date} blocks={blocks} index={index} select={selectAt} language={language} t={t} />
      </>}
  </main>;
}
