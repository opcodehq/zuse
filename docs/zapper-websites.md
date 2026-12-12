# Private website forms

Open the Zapper’s chat on the Mac, Linux PC or Windows PC running its home engine. When the site supports private entry, a form replaces the message box. Check the address and the Zapper’s reason before typing. Decline if either looks wrong.

- **Send once** gives the displayed site the fields you entered. The Zapper gets a short outcome. It can’t see your entries, the site’s reply or your saved items.
- **Remember reusable fields** marks the fields Zuse will save locally. Choose a separate passphrase for that item. Keep it somewhere safe. Zuse can’t recover it.
- **Use saved** unlocks the matching item with its passphrase. Enter verification codes yourself each time. You still choose whether to send. **Forget** removes the item from this profile.
- **Review purchase** shows the merchant, order, currency and total from the site. Check them and click **CONFIRM** to pay. Enter won’t pay. You can go back or decline. Leaving the chat cancels a pending review. A request expires after ten minutes.

Only **completed** means the merchant confirmed the purchase. **Submitted** means the website accepted the form. If the result is unclear, check the order directly with the merchant before doing anything else. Closing the app can’t undo a payment already sent.

## Which sites work

The site needs a dedicated public HTTPS form endpoint. Zuse sends a form directly to that address. It doesn’t use browser cookies, open a signed-in tab, run scripts, follow redirects or give the Zapper a login session. Sites that need a browser challenge, a separate payment frame or a redirect to finish signing in won’t work. There’s no vault on the web client, on paired devices or in cloud sync. Run the desktop with its embedded engine.

The site receives the values you send and controls what happens to them. Use a site you trust. Only enter card details on a **checkout** request, never in a custom field or a chat message. Saving is local to the account, profile, Zapper, exact HTTPS origin, form kind and set of reusable fields. Reusable fields are limited to named login, contact, address and card fields. PINs, security codes, verification codes and custom fields are for one use. The encrypted item is saved when you send or confirm, even if the site later rejects the form.

## For site owners

Serve one UTF-8, XML-compatible HTML form as the entire response to GET. Return HTTP 200, `Content-Type: text/html` or `application/xhtml+xml`, and a strong ETag such as `"revision1"`. Use the same canonical HTTPS address for GET and POST. Leave credentials, query strings and fragments out of the URL. A checkout might return this form.

```html
<form data-zuse="checkout" method="post" action="/orders/42"
      data-order="order42" data-merchant="Orchard Supply"
      data-description="One garden apron" data-total="24.95" data-currency="USD">
  <input type="text" name="cc-number" autocomplete="cc-number"/>
  <input type="text" name="cc-exp" autocomplete="cc-exp"/>
  <input type="password" name="cc-csc" aria-label="Security code"/>
</form>
```

- Use `login` with `username` and `current-password`, `checkout` with `cc-number` and the five order attributes above, or `fields` for other requests. Only checkout takes payment. Serve the actual order and total from merchant records. Use a positive decimal with two fractional digits and a three-letter uppercase currency code.
- Provide one to eight required inputs of type `text`, `email`, `tel` or `password`. Use unique names of up to 48 letters, digits, hyphens or underscores. Label custom and one-time fields with `aria-label`. For a reusable field, set `autocomplete` to its name. Besides the names above, Zuse recognizes `cc-name` on checkouts and `name`, `email`, `tel`, `street-address` and `postal-code` on contact and checkout forms. Use printable ASCII for labels and order details. Keep the page under 32 KiB. Extra controls, scripts and hidden fields aren’t supported.
- Zuse checks the full form and its ETag again before posting URL-encoded fields. Enforce `If-Match` atomically with the transaction. Reject changes, expired orders and repeat payments. Every order needs an immutable, unique ID. Zuse sends it as `Idempotency-Key` and records a local fingerprint before sending so restarting won’t replay an uncertain payment.
- Return HTTP 201 and `Zuse-Completed-Order` with the exact order ID only after completing the purchase. Other successful responses count as submitted. Zuse discards response bodies.
