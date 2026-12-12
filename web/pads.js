// Name events for the person using the sound; keep engine IDs for links and files.
export const groups = {
  ui: ['ui-click', 'ui-confirm', 'ui-error', 'ui-unlock', 'ui-notification', 'ui-whoosh'],
  game: ['game-coin', 'game-laser', 'ui-wood-tap', 'game-sword', 'game-explosion', 'sfx-kill-confirm'],
};
const labels = {
  'ui-click': 'Button Click', 'ui-confirm': 'Success', 'ui-error': 'Error',
  'ui-wood-tap': 'Wood Tap', 'game-coin': 'Coin Pickup', 'sfx-ui-taptic': 'UI Taptic',
};

export function soundName(id) {
  return labels[id] || id.replace(/^(ui|game|sfx|music|ambient)-/, '').replaceAll('-', ' ')
    .replace(/\b\w/g, c => c.toUpperCase());
}

// Original 16 × 16 sprites: body, shaded edge, glint. No images to fetch.
const sprites = {
  'ui-click': ['#8bbaff',
    'M4 2h1v1h1v1h1v1h1v1h1v1h1v1h1v1h2v1H9v2h1v2H8v-2H7v-2H6v1H5v1H4zM1 2h1v1H1zM2 0h1v2H2zM6 0h1v2H6zM7 2h2v1H7zM0 5h3v1H0z',
    'M4 12h1v-1h1v-1H4zM8 14h2v-2h1v3H8zM9 10h4v1H9z',
    'M4 2h1v1h1v1h1v1h1v1H7V5H6V4H5v6H4z'],
  'ui-confirm': ['#63f2cb',
    'M6 2h2v3h1v2h2v1h2v1h-2v1H9v2H8v3H6v-3H5v-2H3V9H1V8h2V7h2V5h1zM12 0h1v2h2v1h-2v2h-1V3h-2V2h2zM13 11h1v1h1v1h-1v1h-1v-1h-1v-1h1z',
    'M7 9h4v1H9v2H8v3H6v-2h1z',
    'M6 4h1v5H3V8h2V7h1zM12 1h1v2h-2V2h1z'],
  'ui-error': ['#ff817c',
    'M4 1h8v1h2v2h1v8h-1v2h-2v1H4v-1H2v-2H1V4h1V2h2z',
    'M1 10h1v2h2v1h8v-1h2v-2h1v2h-1v2h-2v1H4v-1H2v-2H1z',
    'M4 2h7v1H4zM3 3h1v1H3z',
    'M5 4h2v2h2V4h2v3h-1v2h1v3H9v-2H7v2H5V9h1V7H5z'],
  'ui-unlock': ['#ffd273',
    'M3 7h10v1h1v6h-1v1H3v-1H2V8h1zM4 7V3h1V2h1V1h5v1h1v1h1v2h-2V3H6v4z',
    'M2 12h1v1h10v-1h1v2h-1v1H3v-1H2zM4 6h2v1H4z',
    'M3 7h10v1H4v3H3zM6 1h5v1H6zM5 2h1v1H5z',
    'M7 9h2v3H7z'],
  'ui-notification': ['#c2a1ff',
    'M7 1h2v2h2v1h1v2h1v4h1v1h1v2H1v-2h1v-1h1V6h1V4h1V3h2zM6 14h4v1H9v1H7v-1H6z',
    'M11 5h1v1h1v4h1v1h1v2H1v-1h10v-1h1v-1h-1z',
    'M6 4h2v1H6v1H5v3H4V6h1V5h1zM2 11h6v1H2z'],
  'ui-whoosh': ['#77def6',
    'M2 6h8V4H8V3h1V2h2v1h1v4h-1v1H2zM0 9h14V8h-1V7h2v1h1v2h-1v1H0zM4 12h7v1h1v2h-1v1H9v-1H8v-1h2v-1H4zM3 3h4v1H3z',
    'M2 7h9v1H2zM0 10h15v1H0z',
    'M2 6h5v1H2zM0 9h8v1H0zM9 2h2v1H9z'],
  'game-coin': ['#ffcf58', 'M6 1h5v1h2v2h1v8h-1v2h-2v1H6v-1H4v-2H3V4h1V2h2z',
    'M10 1h1v1h2v2h1v8h-1v2h-2v1H8v-1h2v-2h1V4h-1zM6 5h2v6H6z', 'M5 3h4v1H5zM4 4h1v7H4zM7 5h1v5H7z'],
  'game-laser': ['#ff86bb', 'M6 1h4v4h4L8 11v2H6v2H4l2-6H2V8z', 'M8 5h6l-6 6v2H6v2H4z', 'M7 1h2L5 7H3zM7 6h4l-5 5z'],
  'ui-wood-tap': ['#ffb378', 'M3 3h10v1h2v9H3v-1H1V5h2z', 'M1 9h2v2h12v2H3v-1H1zM6 6h5v1H6zM8 9h6v1H8z', 'M3 3h10v1H3zM2 5h2v6H2zM6 8h3v1H6z'],
  'game-sword': ['#97c4ff', 'M11 1h4v4L7 13l-4-4zM1 13h2v-2h2v2H3v2H1z', 'M14 2h1v3L7 13v-4z', 'M3 9l8-8h3L5 10zM2 8h2v2h2v2h2v2H6v-2H4v-2H2z'],
  'game-explosion': ['#ff8561', 'M3 1l4 3 4-4v5l5-2-3 5 3 4-6-1-2 5-2-4-6 1 3-5-3-4 5 1z', 'M0 13l6-4h5l5 3-6-1-2 5-2-4z', 'M5 5l3 2 2-3v4l2 2H9l-2 2V9H4z'],
  'sfx-kill-confirm': ['#69e7c6', 'M7 0h2v5H7zM7 11h2v5H7zM0 7h5v2H0zM11 7h5v2h-5zM2 2h4v1H3v3H2zM10 2h4v4h-1V3h-3zM2 10h1v3h3v1H2zM13 10h1v4h-4v-1h3z', '', 'M7 7h2v2H7z'],
};

export function soundPad(preset) {
  const btn = document.createElement('button');
  btn.className = 'pad';
  btn.dataset.preset = preset.name;
  btn.title = preset.description;
  const [color, face, shade, light, cut] = sprites[preset.name] || [
    { music:'#c2a1ff', game:'#ffd273', ambient:'#77def6' }[preset.category] || '#63f2cb',
    'M1 6h2v4H1zM4 3h2v10H4zM7 1h2v14H7zM10 5h2v6h-2zM13 7h2v2h-2z',
  ];
  btn.style.setProperty('--pad', color);
  btn.innerHTML = `<svg class="pixel" aria-hidden="true" viewBox="0 0 16 16">
    <path fill="currentColor" d="${face}"/><path fill="#101423" opacity=".3" d="${shade || ''}"/>
    <path fill="white" opacity=".6" d="${light || ''}"/><path fill="#311e2d" d="${cut || ''}"/>
    </svg><svg class="cue" aria-hidden="true"><use href="#play"/></svg>`;
  btn.append(soundName(preset.name));
  return btn;
}
