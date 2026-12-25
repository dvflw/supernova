import { useLayoutEffect, useRef, useState } from 'react';

/**
 * How wide to draw a chart. Wide screens scale a 640-unit drawing up. Narrower
 * ones get a drawing of their own width, so its text keeps its size.
 */
export function useChartWidth() {
    const box = useRef<HTMLDivElement>(null);
    const [width, setWidth] = useState(640);
    useLayoutEffect(() => {
        if (!box.current) return;
        const measure = () => setWidth(Math.min(640, Math.max(240, Math.round(box.current?.clientWidth || 640))));
        measure();
        const observer = new ResizeObserver(measure);
        observer.observe(box.current);
        return () => observer.disconnect();
    }, []);
    return [box, width] as const;
}
