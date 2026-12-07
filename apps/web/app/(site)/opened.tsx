import { Landing } from '@/components/landing/Landing';

// The landing, opened on one of its sections. The menu's three ways into the page are addresses of
// their own, with no "#" in them: simulator, limit-orders and dmm. A script at the end of the page
// scrolls to the section as soon as its HTML is all there, before the browser's first picture, so a
// visitor who opens one of these addresses lands on the section and not on the top of the page.
export function Opened({ section }: { section: string }) {
  return (
    <>
      <Landing />
      <script dangerouslySetInnerHTML={{ __html: `document.getElementById('${section}')?.scrollIntoView({ behavior: 'instant' });` }} />
    </>
  );
}
