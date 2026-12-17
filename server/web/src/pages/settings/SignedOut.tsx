import { useState } from "react";
import { PageHeader } from "../../components/bits";
import { SignInModal } from "../../components/SignInOptions";
import { Alert, Button } from "../../ui/kit";

/** A settings page that needs an account, opened signed out: says so and offers to sign in, as Monitors does. */
export function SignedOut({ title, subtitle, message, description }: { title: string; subtitle?: string; message: string; description: string }) {
  const [signingIn, setSigningIn] = useState(false);
  return (
    <>
      <PageHeader title={title} subtitle={subtitle} />
      <Alert type="info" showIcon message={message} description={description} action={<Button onClick={() => setSigningIn(true)}>Sign in</Button>} />
      <SignInModal open={signingIn} onClose={() => setSigningIn(false)} />
    </>
  );
}
