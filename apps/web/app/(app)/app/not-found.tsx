import { AppFooter, AppHeader, AppLink } from '@/components/AppShell';

// An address under the app that matches no page (the catch-all route beside this file sends it
// here), in the look the app's pages have today.

export default function NotFound() {
  return (
    <>
      <AppHeader>
        <AppLink path="/">Set up</AppLink>
      </AppHeader>
      <main className="mx-auto max-w-[1200px] px-5">
        <div className="grid gap-4 pb-24 pt-14">
          <p className="pd-caption">404 · Not found</p>
          <h1 className="pd-title">No page here.</h1>
          <p className="max-w-xl text-[15px] leading-7 text-muted">
            That address has no page. <AppLink path="/">Set up PINS</AppLink> or <AppLink path="/guide">read the guide</AppLink>.
          </p>
        </div>
      </main>
      <AppFooter bot="pinsbot" cfg={null} />
    </>
  );
}
