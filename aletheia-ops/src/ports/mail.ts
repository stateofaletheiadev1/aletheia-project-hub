// Letters from the workbench (ADR 0013). The workbench has no mail account of its own: it hands a
// structured letter to aletheiagov.org, which lays it out in the house letter and sends it.

export type Letter = {
  to: string;
  cc?: string[];
  /** Where replies go; aletheiagov.org's default (info@) when absent. */
  replyTo?: string[];
  subject: string;
  /** The preview line mail programs show next to the subject. */
  preheader: string;
  /** Small capitals above the heading. */
  kicker: string;
  heading: string;
  greeting: string;
  paragraphs: string[];
  reference?: { label: string; value: string };
  details?: { title: string; rows: [string, string][] };
  steps?: { title: string; items: string[] };
  /** The one thing the reader is asked to do: an https link. */
  action?: { label: string; href: string };
  closing?: string[];
  signature: { name: string; role: string };
  /** The line above the signature; null for automatic notices. */
  valediction?: string | null;
  footerNote?: string;
};

export type Delivery = "sent" | "refused" | "unavailable";

export interface Mailer {
  /** `actorId` names the official on whose action the letter is sent (recorded by aletheiagov.org). */
  send(letter: Letter, actorId: string): Promise<Delivery>;
}
