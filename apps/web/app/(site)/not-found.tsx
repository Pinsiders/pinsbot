import { appUrl } from '../../lib/site';
import { Mark } from '../../components/ui';
import '../../components/landing/landing.css';

// An address that matches no page (the catch-all route beside this file sends it here): the
// landing's masthead, then one line and the two ways back.

export default function NotFound() {
  return (
    <div className="lp">
      <header className="lp-mast">
        <div className="lp-wrap lp-mast__row">
          <a className="lp-brand" href="/" aria-label="PINS, back to the landing">
            <Mark />
            PINS
          </a>
        </div>
      </header>

      <main className="lp-wrap lp-missing">
        <p className="lp-label lp-label--violet">404 · Not found</p>
        <h1 className="lp-h1 lp-missing__title">No page here.</h1>
        <p className="lp-lead">That address has no page. The trade starts with a reply.</p>
        <div className="lp-missing__acts">
          <a className="lp-btn" href="/">
            Back to the start
          </a>
          <a className="lp-link" href={appUrl('/guide')}>
            Read the guide
          </a>
        </div>
      </main>
    </div>
  );
}
