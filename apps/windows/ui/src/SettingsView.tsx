import { CircleDot, Database, Info, Settings2, ShieldCheck, Sparkles, Stethoscope } from 'lucide-react';
import { type ReactNode, useCallback, useState } from 'react';
import { client, type Language } from './api';
import { ReadState, type Theme, type Translate, useRead } from './ui';

const sections = [
  { id: 'record', key: '记录', Icon: CircleDot },
  { id: 'ai', key: 'AI', Icon: Sparkles },
  { id: 'privacy', key: '隐私与访问', Icon: ShieldCheck },
  { id: 'data', key: '数据', Icon: Database },
  { id: 'advanced', key: '高级', Icon: Settings2 },
  { id: 'diagnostics', key: '诊断', Icon: Stethoscope },
  { id: 'about', key: '关于', Icon: Info },
] as const;
type Section = typeof sections[number]['id'];
type Api = ReturnType<typeof client>;

function SettingRow({ title, detail, children }: { title: string; detail?: string; children?: ReactNode }) {
  return <div className="setting-row">
    <div><strong>{title}</strong>{detail && <p className="secondary">{detail}</p>}</div>{children}
  </div>;
}

function Models({ api, t }: { api: Api; t: Translate }) {
  const read = useCallback(() => api.workflows<{ enabled: boolean }>('organization'), [api]);
  const result = useRead(read);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);

  async function setOrganization(enabled: boolean) {
    setBusy(true);
    setFailed(false);
    try { await api.workflows('set_organization', { enabled }); result.reload(); }
    catch { setFailed(true); }
    finally { setBusy(false); }
  }

  return <>
    <section>
      <h2>{t('模型服务')}</h2>
      <SettingRow title={t('服务商', 'Provider')} detail={t('原型尚未接入模型服务', 'Model service is unavailable in this preview')} />
    </section>
    <section>
      <h2>{t('自动整理', 'Automatic organization')}</h2>
      <SettingRow title={t('让 Candid 整理')} detail={t('将已有记录整理成活动和认识', 'Turn existing records into activities and insights')}>
        {result.value ? <button type="button" role="switch" aria-label={t('让 Candid 整理')}
          aria-checked={result.value.enabled} disabled={busy} className="toggle" onClick={() => void setOrganization(!result.value!.enabled)}><span /></button> : null}
      </SettingRow>
      {!result.value && <ReadState failed={result.failed} retry={result.reload} t={t} />}
      {failed && <p role="alert">{t('未能保存更改', 'Could not save changes')}</p>}
    </section>
  </>;
}

export function SettingsView({ api, t, theme, setTheme, language, setLanguage, demo }: {
  api: Api; t: Translate; theme: Theme; setTheme: (theme: Theme) => void;
  language: Language; setLanguage: (language: Language) => void; demo: boolean;
}) {
  const [section, setSection] = useState<Section>('record');
  const active = sections.find(({ id }) => id === section) ?? sections[0];
  return <main className="settings page-content">
    <nav className="settings-sidebar" aria-label={t('设置')}>
      <p className="secondary">{t('设置')}</p>
      {sections.map(({ id, key, Icon }) => <button key={id} type="button" onClick={() => setSection(id)}
        aria-current={section === id ? 'true' : undefined}><Icon size={18} />{t(key)}</button>)}
    </nav>
    <div className="settings-content">
      <h1>{t(active.key)}</h1>
      {section === 'record' && <>
        <section><h2>{t('系统采集', 'System capture')}</h2>
          <SettingRow title={t('屏幕和应用', 'Screen and apps')} detail={t('尚未接入 Windows 系统采集', 'Windows system capture is not connected')} />
          <SettingRow title={t('录音')} detail={t('尚未接入 Windows 音频', 'Windows audio is not connected')} />
        </section>
        <section><h2>{t('界面', 'Interface')}</h2>
          <SettingRow title={t('外观')}>
            <select aria-label={t('外观')} value={theme} onChange={(event) => setTheme(event.target.value as Theme)}>
              <option value="system">{t('跟随系统', 'System')}</option>
              <option value="light">{t('浅色', 'Light')}</option>
              <option value="dark">{t('深色', 'Dark')}</option>
            </select>
          </SettingRow>
          <SettingRow title={t('语言', 'Language')}>
            <select aria-label={t('语言', 'Language')} value={language} onChange={(event) => setLanguage(event.target.value as Language)}>
              <option value="zh">简体中文</option><option value="en">English</option>
            </select>
          </SettingRow>
        </section>
      </>}
      {section === 'ai' && <Models api={api} t={t} />}
      {section === 'privacy' && <section><h2>{t('系统权限', 'System permissions')}</h2>
        <SettingRow title={t('屏幕截图', 'Screen capture')} detail={t('尚未接入 Windows 系统授权', 'Windows permission management is not connected')} />
        <SettingRow title={t('麦克风', 'Microphone')} detail={t('尚未接入 Windows 系统授权', 'Windows permission management is not connected')} />
      </section>}
      {section === 'data' && <section><h2>{t('当前数据来源', 'Current data source')}</h2>
        <SettingRow title={demo ? t('合成样例') : t('本地核心', 'Local core')} />
      </section>}
      {section === 'advanced' && <section><h2>{t('界面', 'Interface')}</h2>
        <SettingRow title={t('搜索')}><kbd>Ctrl</kbd> <kbd>K</kbd></SettingRow>
        <SettingRow title={t('显示悬浮球', 'Show quick panel')}><kbd>Ctrl</kbd> <kbd>Shift</kbd> <kbd>Space</kbd></SettingRow>
      </section>}
      {section === 'diagnostics' && <section><h2>{t('连接', 'Connection')}</h2>
        <SettingRow title={demo ? t('合成样例') : t('本地核心', 'Local core')}
          detail={demo ? t('当前使用合成数据', 'Currently showing synthetic data') : undefined} />
      </section>}
      {section === 'about' && <section><h2>Candid</h2><p className="secondary">{t('Windows 界面原型', 'Windows UI preview')}</p></section>}
    </div>
  </main>;
}
