import type { ThemeId } from '../types';

export interface FrostedSkin {
  id: ThemeId;
  code: string;
  name: string;
  short: string;
  desc: string;
  isDark: boolean;
  previewBg: string;
  previewWinBg: string;
  previewSideBg: string;
  previewMainBg: string;
  previewBorder: string;
  previewAccent: string;
  previewLine: string;
  treePalette: string[];
  treeText: string;
  treeSub: string;
}

export const SKINS: Record<ThemeId, FrostedSkin> = {
  'frost-light': {
    id: 'frost-light',
    code: 'A',
    name: '晨雾瓷白',
    short: '晨雾瓷白',
    desc: 'macOS 浅色磨砂 · 石墨黑主钮 · 极净留白与发丝线',
    isDark: false,
    previewBg: 'radial-gradient(60% 60% at 20% 20%, #d4e1f0, #ebe5dd)',
    previewWinBg: 'rgba(248, 249, 251, 0.78)',
    previewSideBg: 'rgba(236, 240, 245, 0.68)',
    previewMainBg: 'rgba(255, 255, 255, 0.80)',
    previewBorder: 'rgba(15, 23, 42, 0.10)',
    previewAccent: '#16181d',
    previewLine: 'rgba(15, 23, 42, 0.10)',
    treePalette: ['#7c9bb8', '#8c96b8', '#7ba89e', '#9aa6b2', '#a896ad', '#c2a684', '#86a9bf', '#93ad98'],
    treeText: '#ffffff',
    treeSub: 'rgba(255, 255, 255, 0.86)',
  },
  'smoked-dark': {
    id: 'smoked-dark',
    code: 'B',
    name: '曜石烟熏',
    short: '曜石烟熏',
    desc: 'Raycast / Linear 暗灰磨砂 · 哑光白主钮 · 零霓虹感',
    isDark: true,
    previewBg: 'radial-gradient(60% 60% at 20% 20%, #2b2f3c, #0a0b0e)',
    previewWinBg: 'rgba(20, 21, 25, 0.84)',
    previewSideBg: 'rgba(15, 16, 19, 0.72)',
    previewMainBg: 'rgba(26, 28, 34, 0.76)',
    previewBorder: 'rgba(255, 255, 255, 0.10)',
    previewAccent: '#f2f3f5',
    previewLine: 'rgba(255, 255, 255, 0.10)',
    treePalette: ['#4a5b73', '#56526e', '#3f635c', '#5a606c', '#6b5360', '#705e47', '#44606b', '#4d6150'],
    treeText: '#f4f5f7',
    treeSub: 'rgba(244, 245, 247, 0.72)',
  },
  'warm-sand': {
    id: 'warm-sand',
    code: 'C',
    name: '暖沙纸雾',
    short: '暖沙纸雾',
    desc: '温润燕麦磨砂白 · 克制赤橙点缀 · 柔和亲和耐看',
    isDark: false,
    previewBg: 'radial-gradient(60% 60% at 20% 20%, #eadfd2, #e2e0db)',
    previewWinBg: 'rgba(251, 249, 246, 0.80)',
    previewSideBg: 'rgba(244, 240, 234, 0.70)',
    previewMainBg: 'rgba(255, 254, 252, 0.82)',
    previewBorder: 'rgba(28, 25, 23, 0.10)',
    previewAccent: '#e0562b',
    previewLine: 'rgba(28, 25, 23, 0.10)',
    treePalette: ['#c97b5d', '#8e9b90', '#b89b72', '#7f93a3', '#a68782', '#9b957c', '#b5886d', '#87969e'],
    treeText: '#ffffff',
    treeSub: 'rgba(255, 255, 255, 0.86)',
  },
  'glacier-dark': {
    id: 'glacier-dark',
    code: 'D',
    name: '冰川通透 · 暗',
    short: '冰川暗雾',
    desc: '莫兰迪柔光透底 · 纯中性强模糊暗雾玻璃',
    isDark: true,
    previewBg: 'radial-gradient(55% 65% at 20% 22%, #6d89a8, transparent 66%), radial-gradient(55% 60% at 80% 20%, #8f7e99, transparent 64%), #2d3642',
    previewWinBg: 'rgba(28, 30, 36, 0.48)',
    previewSideBg: 'rgba(22, 24, 30, 0.36)',
    previewMainBg: 'rgba(255, 255, 255, 0.08)',
    previewBorder: 'rgba(255, 255, 255, 0.24)',
    previewAccent: 'rgba(255, 255, 255, 0.92)',
    previewLine: 'rgba(255, 255, 255, 0.16)',
    treePalette: ['#5d7a96', '#726682', '#4f7378', '#7d7369', '#62786c', '#697287', '#7d6b75', '#556f80'],
    treeText: '#ffffff',
    treeSub: 'rgba(255, 255, 255, 0.78)',
  },
  'glacier-light': {
    id: 'glacier-light',
    code: 'D2',
    name: '冰川通透 · 浅',
    short: '冰川浅雾',
    desc: '莫兰迪柔光透底 · 纯中性高透浅雾玻璃',
    isDark: false,
    previewBg: 'radial-gradient(55% 65% at 20% 22%, #9db7d4, transparent 66%), radial-gradient(55% 60% at 80% 20%, #c6b6cf, transparent 64%), #cbd3dc',
    previewWinBg: 'rgba(255, 255, 255, 0.54)',
    previewSideBg: 'rgba(255, 255, 255, 0.38)',
    previewMainBg: 'rgba(255, 255, 255, 0.60)',
    previewBorder: 'rgba(255, 255, 255, 0.72)',
    previewAccent: '#161922',
    previewLine: 'rgba(15, 23, 42, 0.12)',
    treePalette: ['#6a89a8', '#84789c', '#628f96', '#9a8a78', '#6f9482', '#73829e', '#967c8a', '#63849c'],
    treeText: '#ffffff',
    treeSub: 'rgba(255, 255, 255, 0.88)',
  },
};

export const SKIN_ORDER: ThemeId[] = [
  'frost-light',
  'smoked-dark',
  'warm-sand',
  'glacier-dark',
  'glacier-light',
];

export function normalizeTheme(id?: string): ThemeId {
  if (id && id in SKINS) return id as ThemeId;
  return 'frost-light';
}

export function getSkin(id?: string): FrostedSkin {
  return SKINS[normalizeTheme(id)];
}

export function applySkinToRoot(id?: string): FrostedSkin {
  const skin = getSkin(id);
  document.documentElement.dataset.theme = skin.id;
  document.documentElement.style.colorScheme = skin.isDark ? 'dark' : 'light';
  return skin;
}
