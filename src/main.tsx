import React from 'react';
import ReactDOM from 'react-dom/client';
import { invoke } from '@tauri-apps/api/core';
import App from './App';
import './styles/tokens.css';
import './styles/app.css';

const log = (m: string) => {
  try {
    invoke('frontend_log', { msg: m }).catch(() => {});
  } catch {
    /* 浏览器预览时没有 Tauri，忽略 */
  }
};

window.addEventListener('error', (e) => {
  log(`error: ${e.message} @ ${e.filename}:${e.lineno}:${e.colno}`);
});
window.addEventListener('unhandledrejection', (e) => {
  log(`unhandledrejection: ${String(e.reason)}`);
});

try {
  ReactDOM.createRoot(document.getElementById('root')!).render(
    <React.StrictMode>
      <App />
    </React.StrictMode>,
  );
} catch (err) {
  log(`render threw: ${String(err)}`);
}
