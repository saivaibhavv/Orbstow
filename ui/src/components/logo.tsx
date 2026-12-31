/** The same drawing as src-tauri/icons/icon.svg. */
export function Logo({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 512 512" aria-hidden="true" className={className}>
      <rect x="16" y="16" width="480" height="480" rx="116" fill="#F8FAFC" />
      <rect x="18" y="18" width="476" height="476" rx="114" fill="none" stroke="#0F172A" strokeOpacity=".12" strokeWidth="4" />
      <g transform="translate(256 256) scale(1.06) translate(-256 -257)">
        <path fill="#0F172A" d="M239 344 112 286c-9-4-9 40 0 44l127 74c10 6 24 6 34 0l127-74c9-4 9-48 0-44l-127 58c-10 5-24 5-34 0z" />
        <path fill="#60A5FA" d="M239 284 112 226c-9-4-9 34 0 38l127 74c10 6 24 6 34 0l127-74c9-4 9-42 0-38l-127 58c-10 5-24 5-34 0z" />
        <path fill="#2563EB" d="M238 112c11-6 25-6 36 0l124 66c11 6 11 20 0 26l-124 66c-11 6-25 6-36 0l-124-66c-11-6-11-20 0-26z" />
      </g>
    </svg>
  );
}
