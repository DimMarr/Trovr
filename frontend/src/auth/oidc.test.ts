import { UserManager } from 'oidc-client-ts'
import { expect, test } from 'vitest'

import { userManagerSettings } from '@/auth/oidc'

test('silent renewal never falls back to an iframe', async () => {
  const manager = new UserManager(
    userManagerSettings({ issuer: 'https://idp.example.com/realms/trovr', client_id: 'trovr' }),
  )

  await expect(manager.signinSilent()).rejects.toThrow('No silent_redirect_uri configured')
  expect(document.querySelector('iframe')).toBeNull()
})
