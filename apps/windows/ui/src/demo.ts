import wire from '../../../../core/fixtures/context-tools/app-wire.json';
import { localDate, visitDate, type Attention, type Audience, type Block, type Entry,
  type Evidence, type Language, type Loop, type Reference, type Thread, type Today, type Transport } from './api';

const copy = (language: Language, zh: string, en: string) => language === 'en' ? en : zh;
const reference: Reference = { ...wire.work_thread.response.blocks[0].refs[1] };
const collection = <T>(items: T[]) => ({ items, next_cursor: null });
const stamp = (date: string, hour: number, minute = 0) => visitDate(date).setHours(hour, minute, 0, 0);

export function createDemoTransport(): Transport {
  let open = true;
  let organization = true;
  let audience: Audience = 'local_ai';
  let corrected: string | undefined;
  let note: string | undefined;
  let attentionVisible = true;

  function blocks(date: string, language: Language): Block[] {
    const t = (zh: string, en: string) => copy(language, zh, en);
    return [
      { id: 'demo-layout', start: stamp(date, 9, 12), end: stamp(date, 9, 42), main: t('梳理交互流程', 'Outline the interaction flow'), refs: [reference], sourceLabel: 'Figma', preview: 'document' },
      { id: 'demo-notes', start: stamp(date, 10, 5), end: stamp(date, 10, 25), main: t('灯塔项目评审', 'Lighthouse project review'), refs: [reference], sourceLabel: 'Chrome', preview: 'web' },
      { id: 'demo-chat', start: stamp(date, 10, 30), end: stamp(date, 10, 47), main: t('确认待发的修订稿', 'Confirm the revised draft'), refs: [reference], sourceLabel: t('消息', 'Messages'), preview: 'message' },
      { id: 'demo-audio', start: stamp(date, 11, 3), end: stamp(date, 11, 29), main: t('同步设计细节', 'Discuss the design details'), refs: [reference], sourceLabel: t('录音', 'Recording'), preview: 'audio' },
    ];
  }

  return async (request, language) => {
    const t = (zh: string, en: string) => copy(language, zh, en);
    const args = (request.body ?? {}) as Record<string, unknown>;
    const ok = (body: unknown) => ({ status: 200, body });
    const fail = () => ({ status: 404, body: { error: { code: 'not_found' } } });
    if (request.path === '/local/workflows') {
      if (args.action === 'set_organization' && typeof args.enabled === 'boolean') organization = args.enabled;
      return ok({ enabled: organization });
    }

    const selectedDate = typeof args.date === 'string' ? args.date : localDate();
    const isToday = selectedDate === localDate();
    const activity = blocks(selectedDate, language);
    const thread: Thread = {
      ...wire.work_thread.response,
      title: t('灯塔项目评审', 'Lighthouse project review'),
      summary: t('归并第二轮评审意见。', 'Consolidate feedback from the second review.'),
      detail: t('修订交互方案后，把更新稿发给评审组。', 'Update the interaction proposal and send the draft to the review team.'),
      refs: [reference], blocks: activity,
    };
    const loop: Loop = {
      id: 'demo-draft', what: t('发出修订稿', 'Send the revised draft'),
      due: stamp(selectedDate, 16), refs: [reference],
    };
    const schedule = [{ id: 'demo-meeting', title: t('方案评审', 'Proposal review'), start: stamp(selectedDate, 15), refs: [] }];

    switch (args.action) {
      case 'today': {
        const base = isToday ? wire.today.response : wire.history.response;
        const result: Today = {
          ...base, date: selectedDate, now: isToday ? { thread } : null,
          waiting_on_you: isToday ? open ? [loop] : [] : null,
          near_meetings: isToday ? schedule : null, schedule, threads: [thread],
          gaps: [], review: isToday ? null : t('整理项目反馈并确认下一步。', 'Reviewed project feedback and confirmed next steps.'),
          review_refs: [reference], activity_blocks: collection(activity),
        };
        return ok(result);
      }
      case 'work_thread':
        return ok(thread);
      case 'loop_state':
        open = false;
        return ok({ ok: true });
      case 'about_me': {
        const base = wire.about_me.response.items[0];
        const entry: Entry = {
          ...base, question: t('在做什么', 'What you’re working on'),
          line: corrected ?? t('正在整理灯塔项目第二轮评审。', 'You’re organizing the second Lighthouse project review.'),
          paragraph: t('从本周的项目对话和评审记录整理。', 'From this week’s project conversations and review notes.'),
          refs: [reference], audience,
        };
        const entries = note
          ? [entry, { id: 'demo-note', question: t('记一笔', 'Note'), line: note, audience: 'self' }]
          : [entry];
        return ok(collection(entries));
      }
      case 'correct':
        if (typeof args.text === 'string') corrected = args.text;
        return ok({ ok: true });
      case 'audience':
        if (args.level === 'self' || args.level === 'local_ai' || args.level === 'external') audience = args.level;
        return ok({ ok: true });
      case 'note':
        if (typeof args.content === 'string') note = args.content;
        return ok({ ok: true });
      case 'collaboration_profile':
        return ok({ text: '', preview: null, version: 0 });
      case 'context_reference': {
        if (args.id !== reference.id || args.revision !== reference.revision ||
            args.revision_fingerprint !== reference.revision_fingerprint) {
          return ok(wire.context_reference.response);
        }
        const evidence: Evidence = {
          status: 'available',
          source: t('项目讨论', 'Project discussion'),
          title: t('灯塔项目评审', 'Lighthouse project review'),
          excerpt: t('周五评审前把交互修订稿发到群里，先合并第二轮标注。', 'Share the revised draft with the team before Friday’s review. Merge the second round of annotations first.'),
          time: stamp(selectedDate, 10, 10),
        };
        return ok(evidence);
      }
      case 'attention': {
        const base = wire.attention.response.items[0];
        const attention: Attention = {
          ...base, text: t('发修订稿之前要请谁确认？', 'Who should check the revised draft before it goes out?'),
          options: [{ id: 'later', label: t('设计组', 'Design team') }, { id: 'now', label: t('先不确认', 'Skip for now') }],
        };
        return ok(collection(attentionVisible ? [attention] : []));
      }
      case 'answer':
      case 'mute':
        attentionVisible = false;
        return ok({ ok: true });
      default:
        return fail();
    }
  };
}
