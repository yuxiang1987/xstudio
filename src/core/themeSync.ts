import { listen } from '@tauri-apps/api/event';
import { ipcClient } from '../store/ipcClient';

export type AppTheme = 'light' | 'dark';

const THEME_STORAGE_KEY = 'kinocap.theme';

export function getStoredTheme(): AppTheme {
  if (typeof window === 'undefined') return 'light';
  try {
    const raw = window.localStorage.getItem(THEME_STORAGE_KEY);
    return raw === 'dark' ? 'dark' : 'light';
  } catch {
    return 'light';
  }
}

export function applyThemeToDocument(theme: AppTheme): void {
  if (typeof document !== 'undefined') {
    document.documentElement.setAttribute('data-theme', theme);
  }
}

export function persistAndBroadcastTheme(theme: AppTheme): void {
  applyThemeToDocument(theme);
  if (typeof window !== 'undefined') {
    try {
      window.localStorage.setItem(THEME_STORAGE_KEY, theme);
    } catch {
      // Ignore storage quota / privacy mode errors.
    }
  }
  void ipcClient.setAppTheme({ theme }).catch(() => {});
}

export function subscribeAppTheme(onTheme: (theme: AppTheme) => void): () => void {
  let active = true;
  let unlistenTauri: (() => void) | null = null;

  const initial = getStoredTheme();
  applyThemeToDocument(initial);
  onTheme(initial);

  const onStorage = (e: StorageEvent) => {
    if (e.key !== THEME_STORAGE_KEY) return;
    const next: AppTheme = e.newValue === 'dark' ? 'dark' : 'light';
    applyThemeToDocument(next);
    onTheme(next);
  };
  if (typeof window !== 'undefined') {
    window.addEventListener('storage', onStorage);
  }

  void listen<{ theme?: string }>('app://theme-changed', (event) => {
    if (!active) return;
    const next: AppTheme = event.payload?.theme === 'dark' ? 'dark' : 'light';
    applyThemeToDocument(next);
    if (typeof window !== 'undefined') {
      try {
        window.localStorage.setItem(THEME_STORAGE_KEY, next);
      } catch {
        // ignore
      }
    }
    onTheme(next);
  })
    .then((fn) => {
      if (!active) {
        fn();
      } else {
        unlistenTauri = fn;
      }
    })
    .catch(() => {});

  return () => {
    active = false;
    if (typeof window !== 'undefined') {
      window.removeEventListener('storage', onStorage);
    }
    if (unlistenTauri) {
      unlistenTauri();
      unlistenTauri = null;
    }
  };
}
