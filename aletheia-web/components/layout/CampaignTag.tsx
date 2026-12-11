'use client';

import { useEffect } from 'react';
import { rememberCampaign } from '@/lib/client/campaign';

/** Notes the campaign tag of the address a visitor arrives at (lib/client/campaign.ts). Renders nothing. */
export function CampaignTag() {
  useEffect(() => {
    rememberCampaign(window.location.search);
  }, []);
  return null;
}
