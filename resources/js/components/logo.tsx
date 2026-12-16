import { cn } from '@/lib/utils';

// The Supernova logos, drawn from the outlines in docs/brand/logos. The symbol
// takes the primary color (lavender on dark, violet on light) and the letters
// take the foreground color, so both follow the theme. Don't redraw or restyle
// them: the brand guidelines ask to keep the tilt, spacing and angled A intact.

// The compact horizontal logo, for widths of 128 to 219 px.
export function Wordmark({ className }: { className?: string }) {
    return (
        <svg viewBox="0 0 4786 628" role="img" aria-label="Supernova" className={cn('h-5 w-auto', className)}>
            <path transform="translate(0 0) scale(1.0000000)" className="fill-primary" fillRule="evenodd" d="M0 382 C129 344 168.952161 309 206.921512 205 A312 312 0 0 1 500 0 A312 312 0 0 1 784.982456 185 C816.177358 255 866 250 1000 243 C815 295 663 345 483 368 C322 389 159 399 0 382Z M191 347 C378 337 603 284 804 267 L693.367526 247 A204 204 0 0 0 500 108 A204 204 0 0 0 296.628419 296Z M214.135171 437.001198 A357.268293 357.268293 0 0 0 809.24591 353.363838 A312 312 0 0 1 500 624 A312 312 0 0 1 214.135171 437.001198Z" />
            <g transform="translate(1188 123) scale(0.542857143)" className="fill-foreground" fillRule="evenodd">
                <path transform="translate(0 0)" d="M562 196H437C429 135 374 98 283 98C207 98 153 129 153 181C153 236 202 256 314 280C462 312 572 352 572 494C572 628 461 712 292 712C111 712 7 632 0 488H128C134 560 194 602 296 602C389 602 445 563 445 507C445 453 396 426 267 399C120 369 27 326 27 196C27 72 132 -12 286 -12C449 -12 553 65 562 196Z" />
                <path transform="translate(729 0)" d="M0 0H127V404C127 529 194 594 301 594C407 594 474 529 474 404V0H601V409C601 604 481 712 301 712C120 712 0 604 0 409Z" />
                <path transform="translate(1520 0)" d="M0 0H306C464 0 562 94 562 231C562 368 464 464 306 464H127V700H0Z M127 113V351H299C382 351 432 302 432 231C432 160 382 113 299 113Z" />
                <path transform="translate(2246 0)" d="M0 0H506V114H127V290H463V402H127V586H510V700H0Z" />
                <path transform="translate(2941 0)" d="M0 0H311C470 0 564 90 564 224C564 324 514 397 416 431L597 700H445L280 451H127V700H0Z M127 113V340H301C386 340 434 297 434 225C434 156 386 113 301 113Z" />
                <path transform="translate(3690 0)" d="M0 0H119L493 480V0H618V700H504L125 215V700H0Z" />
                <path transform="translate(4478 0)" d="M362 -12C567 -12 724 146 724 350C724 554 567 712 362 712C157 712 0 554 0 350C0 146 157 -12 362 -12Z M362 108C228 108 129 212 129 350C129 488 228 592 362 592C496 592 595 488 595 350C595 212 496 108 362 108Z" />
                <path transform="translate(5274 0)" d="M0 0H142L353 532L563 0H701L415 700H286Z" />
                <path transform="translate(5896 0)" d="M0 700L302 0H428L730 700H592L528 543L181 583L133 700Z M232 462L483 432L364 147Z" />
            </g>
        </svg>
    );
}

// The micro symbol, for 16 to 47 px (the favicon uses the same outline).
export function LogoMark({ className }: { className?: string }) {
    return (
        <svg viewBox="10 160 980 680" role="img" aria-label="Supernova" className={cn('h-5 w-auto', className)}>
            <path transform="translate(20 169) scale(0.9600000)" className="fill-primary" fillRule="evenodd" d="M0 417 C105 373 138.892839 330 176.871543 226 A344 344 0 0 1 500 0 A344 344 0 0 1 813.775397 203 C845.231018 273 891 271 1000 259 C814 338 658 395 470 414 C341 428 153 436 0 417Z M235 339 C447 316 554 279 749 279 L688.507294 247 A212 212 0 0 0 500 132 A212 212 0 0 0 291.253743 307Z M193.827836 500.826675 A445.230769 445.230769 0 0 0 839.649139 398.53863 A344 344 0 0 1 500 688 A344 344 0 0 1 193.827836 500.826675Z" />
        </svg>
    );
}
