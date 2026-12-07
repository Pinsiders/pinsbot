import { Landing } from '@/components/landing/Landing';

// The landing, opened on one of its sections. The menu's three ways into the page are addresses of
// their own, with no "#" in them: simulator, limit-orders and dmm. A script at the end of the page
// scrolls to the section as soon as its HTML is all there, before the browser's first picture, so a
// visitor who opens one of these addresses lands on the section and not on the top of the page.
// The page's own fonts arrive after that first picture and can move the section, so it is followed
// once they are there, unless the visitor has already scrolled.
const openOn = (section: string) => `(function(){
var el = document.getElementById('${section}');
if (!el) return;
var to = function () { el.scrollIntoView({ behavior: 'instant' }); };
var left = false;
var mark = function () { left = true; };
window.addEventListener('wheel', mark, { passive: true });
window.addEventListener('touchmove', mark, { passive: true });
window.addEventListener('keydown', mark);
to();
var again = function () { if (!left) to(); };
if (document.fonts && document.fonts.ready) document.fonts.ready.then(again);
window.addEventListener('load', again);
})();`;

export function Opened({ section }: { section: string }) {
  return (
    <>
      <Landing />
      <script dangerouslySetInnerHTML={{ __html: openOn(section) }} />
    </>
  );
}
