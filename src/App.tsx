import { useEffect, useRef, useState } from 'react';
import { api } from './api';
import { BoosterView } from './components/BoosterView';
import { ChatPanel } from './components/ChatPanel';
import { ConfirmSheet } from './components/ConfirmSheet';
import { Main } from './components/Main';
import { SettingsPage } from './components/SettingsPage';
import { Sidebar } from './components/Sidebar';
import { TitleBar } from './components/TitleBar';
import { applySkinToRoot, normalizeTheme } from './lib/skins';
import { useStore } from './state/store';
import type { ThemeId } from './types';

function shouldAllowNativeContextMenu(target: EventTarget | null): boolean {
  if (target instanceof HTMLElement) {
    if (target.closest('input, textarea, [contenteditable="true"]')) {
      return true;
    }
  }
  const sel = window.getSelection()?.toString().trim();
  return !!sel;
}

function useSuppressNativeContextMenu() {
  useEffect(() => {
    const onCtx = (e: MouseEvent) => {
      if (!shouldAllowNativeContextMenu(e.target)) {
        e.preventDefault();
      }
    };
    window.addEventListener('contextmenu', onCtx);
    return () => window.removeEventListener('contextmenu', onCtx);
  }, []);
}

function BoosterPopupApp() {
  const [theme, setTheme] = useState<ThemeId>('frost-light');
  useSuppressNativeContextMenu();

  useEffect(() => {
    let alive = true;
    api
      .getSettings()
      .then((s) => {
        if (!alive) return;
        const t = normalizeTheme(s.theme);
        setTheme(t);
        applySkinToRoot(t);
      })
      .catch(() => applySkinToRoot('frost-light'));
    let unsub: (() => void) | undefined;
    api
      .onThemeChanged((raw) => {
        if (!alive) return;
        const t = normalizeTheme(raw);
        setTheme(t);
        applySkinToRoot(t);
      })
      .then((fn) => {
        if (!alive) {
          fn();
        } else {
          unsub = fn;
        }
      })
      .catch(() => {});
    return () => {
      alive = false;
      unsub?.();
    };
  }, []);

  return (
    <div className="app-root popup-mode">
      <div className="app-backdrop" aria-hidden="true" />
      <div className="app-window popup-window">
        <BoosterView variant="popup" themeOverride={theme} />
      </div>
    </div>
  );
}

const IS_BOOSTER_POPUP =
  typeof window !== 'undefined' &&
  new URLSearchParams(window.location.search).get('mode') === 'booster';

export default function App() {
  if (IS_BOOSTER_POPUP) {
    return <BoosterPopupApp />;
  }
  return <MainApp />;
}

function MainApp() {
  const init = useStore((s) => s.init);
  const theme = useStore((s) => s.theme);
  const started = useRef(false);
  useSuppressNativeContextMenu();

  useEffect(() => {
    applySkinToRoot(theme);
  }, [theme]);

  useEffect(() => {
    if (started.current) return;
    started.current = true;
    init();
  }, [init]);

  useEffect(() => {
    let disposed = false;
    const unsubs: (() => void)[] = [];
    const sub = (p: Promise<() => void>) => {
      p.then((fn) => {
        if (disposed) {
          fn();
        } else {
          unsubs.push(fn);
        }
      }).catch(() => {});
    };
    sub(api.onProgress((p) => useStore.setState({ progress: p })));
    sub(api.onCleanProgress((p) => useStore.getState().handleCleanProgress(p)));
    sub(api.onChatStream((ev) => useStore.getState().handleStreamEvent(ev)));
    sub(api.onMoveProgress((p) => useStore.setState({ moveProgress: p })));
    sub(api.onOrganizeProgress((p) => useStore.setState({ organizeProgress: p })));
    sub(api.onDiagnoseProgress((p) => useStore.setState({ diagnoseProgress: p })));
    return () => {
      disposed = true;
      unsubs.forEach((fn) => fn());
    };
  }, []);

  return (
    <div className="app-root">
      <div className="app-backdrop" aria-hidden="true" />
      <div className="app-window">
        <TitleBar />
        <div className="app-body">
          <Sidebar />
          <Main />
          <ChatPanel />
        </div>
      </div>
      <ConfirmSheet />
      <SettingsPage />
    </div>
  );
}
