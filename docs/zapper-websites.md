# Private website forms in Zappers

Open the requesting Zapper’s chat in the desktop app on its home device. Check the Zapper’s name, its reason for asking and the HTTPS address that will receive the form. A field shows the website’s name or label. If the Zapper suggested a different label, you’ll see that too.

- Choose **Send once** to submit the masked fields without saving them. **Decline** closes the request. Leaving the chat cancels a pending review. Requests expire after ten minutes.
- To save an item, choose **Remember reusable fields…**, check which fields are marked to save, and enter a passphrase of 12 to 1,024 characters. Choose **Save and send**. Saving happens when you send, so the item can remain even if the website rejects the form.
- For cards and purchases, use **Private checkout** only. Select **Review purchase** and check the website, merchant, order, currency and total. **CONFIRM** sends the payment details once and saves the marked fields if you chose to remember them. Enter won’t confirm a payment.

The website receives what you send. Use a site you trust. The Zapper receives only an outcome. It can’t read your entries, see the website’s reply, use a login session or open your vault.

**Submitted** means the website accepted the form. That alone doesn’t establish a successful login or purchase. **Completed** means the merchant confirmed the order. If a payment result is unclear, check with the merchant before taking further action. Stopping a turn or closing Zuse can’t recall a submission that has already left your device.

## Saved items

Choose **Saved items** above the composer in the Zapper’s chat to see logins, cards and contact items by site. You can do this without a pending request or a connection to the merchant. Choose **Forget**, then **Forget permanently** to remove an item. To replace an item, forget it and save a new one the next time you submit a form.

There’s one item per category, HTTPS origin (including the port), Zapper, account, profile and device. Each item is encrypted with a key derived from its own passphrase. Zuse keeps no copy of the passphrase or key. If you lose the passphrase, you can still forget the item. The local database keeps the site and category visible so you can manage locked items. Saved items don’t sync. Use the desktop with its local embedded engine.

On a later request, unlock the item to reuse matching fields. Zuse matches the site’s exact field name, autocomplete role and section. If a site adds a billing postal code before your saved shipping postal code, the billing field stays blank. Check the marked fields before sending. You’ll need to enter any new required fields. Supported roles include username and current password, card number, name and expiration, and contact name, email, phone, street address and postal code.

Custom fields, security codes, PINs and one-time passwords are for one use. Zuse checks each field again when you unlock an item. To reuse a password, the site must mark it as a current password and its name, ID and labels must consistently identify it as a password. Zuse recognizes common English password labels. Unrecognized wording, numeric input modes, validation patterns and extra accessibility descriptions make the field one-use. If the site switches the password prompt to a code sent by text, you can still use your saved username and enter the code yourself.

## Supported sites

Zuse reads ordinary HTML directly from a public HTTPS page. The Zapper supplies the URL, purpose and kind (`login`, `fields` or `checkout`). It can also request fields by their actual HTML name, input type or autocomplete role, and a short label. Each request must match a real input. Zuse shows the other inputs too. A login needs a password input.

Zuse checks the site’s action, controls, labels, order fields and submit button for signs of payment. It also checks the page text when opening the form and again before sending. A note about viewing past orders is fine. A price or authorization to charge a card can block an ordinary form. Zuse doesn’t support purchases that rely on a card the merchant has on file. It recognizes common English payment terms and currency formats. It can miss unfamiliar wording or block a page with an unrelated price. It can’t tell what a merchant does behind the scenes.

Before saving or sending an ordinary form, Zuse checks new and unlocked values locally. International phone numbers and numeric account IDs can contain 12 digits. Two six-digit codes stay separate.

Zuse ignores spaces and punctuation when checking for card numbers. It checks individual values and common card groups across adjacent inputs, such as four groups of four digits. A matching card checksum or a familiar card prefix and length can stop a submission, even if the site calls the number a member ID. This can also block an unrelated number that looks like a card. Use a verified checkout for card details.

The page must work without browser state. Zuse sends a URL-encoded POST to the same HTTPS origin, including the page’s hidden form fields. The action can be a different path. Zuse doesn’t run scripts, carry browser cookies, keep a signed-in session, follow redirects or open a payment frame. Sites that require these features, a challenge or a fresh token on each page load won’t work.

- The page and action need canonical HTTPS URLs up to 200 characters long, with a public hostname and a simple path using letters, digits or `/-._~`. Credentials, queries and fragments are excluded.
- The page must return HTTP 200 and up to 512 KiB of UTF-8 HTML with exactly one matching POST form. Use up to 12 named text, password, email, telephone, number, month, search, URL or textarea controls, up to 64 hidden or submit values and at most one submit button. Names must be unique. An unchecked optional checkbox is ignored. File inputs, selects, required or checked checkboxes, controls outside the form, a base URL and submit buttons that override the action are unsupported.
- Zuse reads the form again before sending. A change to the form, field labels, action, hidden values or strong ETag stops the submission. When the form posts to its own address with a strong ETag, Zuse also sends `If-Match`.

## Checkout example

The merchant supplies the terms in the form. The Zapper can’t set the price. A price printed on the page or an order ID alone is insufficient. Leave optional fields such as a cardholder’s middle name blank if they don’t apply. This example uses a separate payment path and standard HTML.

```html
<form method="post" action="/pay">
  <input type="hidden" name="merchant" value="Orchard Supply">
  <input type="hidden" name="order_id" value="order42">
  <input type="hidden" name="item_name" value="One garden apron">
  <input type="hidden" name="amount" value="24.95">
  <input type="hidden" name="currency" value="USD">
  <label for="pan">Card number</label>
  <input id="pan" name="card_number" autocomplete="cc-number" required>
  <input name="expiry" autocomplete="cc-exp" aria-label="Expiration" required>
  <input name="cvv" autocomplete="cc-csc" aria-label="Security code" required>
  <button>Pay</button>
</form>
```

Zuse also recognizes `merchant_name` or `business`, `order_number` or `invoice`, `description`, `total` and `currency_code` for the corresponding fields above. Use one value for each term, a positive decimal with two fractional digits and a three-letter uppercase currency code.

The merchant must verify the order and total when processing payment, reject stale orders and prevent duplicate charges. Zuse sends the unique order ID as `Idempotency-Key` and records a local fingerprint before sending. It won’t retry a payment automatically, including after a restart or a lost response. The merchant controls the final charge. An HTTP 201 response with `Zuse-Completed-Order` matching the order ID confirms completion. Other successful responses count as submitted. Zuse discards response bodies.
