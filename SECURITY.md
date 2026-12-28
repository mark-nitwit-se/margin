# Security

## Report a problem

Please do not open a public issue for a security problem. Report it on GitHub, where only you and the maintainers see it: open the repository, then **Security**, **Report a vulnerability**.

If that button is not there, open an issue that only asks for a private way to report, without any detail of the problem.

Helpful in a report: what somebody can do with it, the steps to see it, and the commit that you use (`git rev-parse HEAD`). Do not send real data of a library, tokens or passwords.

## Which version

Only the newest commit on `master` gets fixes. There are no releases yet.

## What is known

- An administrator of a server can make a password reset link for a member, and sign in with it. It is a role for people you trust.
- An API token has no end, and with the scope "Add only" it can add pages but not read the library. [docs/API.md](docs/API.md#make-a-token) says what each scope opens, and [docs/IPHONE.md](docs/IPHONE.md) what somebody can do with a token from a phone.
- The copy of the library on a device, and a backup, are not encrypted.
- Margin speaks plain HTTP and needs a proxy with HTTPS on the internet: [docs/REVERSE-PROXY.md](docs/REVERSE-PROXY.md).
- [docs/KNOWN-LIMITS.md](docs/KNOWN-LIMITS.md) and [TODO.md](TODO.md) have the other gaps that we know of.
