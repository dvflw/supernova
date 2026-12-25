/** Whether this person asked their device for less movement. */
export const calm = () => window.matchMedia('(prefers-reduced-motion: reduce)').matches;
