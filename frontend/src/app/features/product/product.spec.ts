import { HttpErrorResponse } from '@angular/common/http';
import { TestBed } from '@angular/core/testing';
import { Observable, Subject, of, throwError } from 'rxjs';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { LifeApi } from '../../life-api';
import { AsdaHit, ProductDetail, ShopFind, SourceDocument } from '../../models';
import { ShopProduct, ShopSignedOut, Shops } from '../../shop';
import { WAITROSE } from '../../shops/waitrose';
import { ProductPage } from './product';

const DETAIL: ProductDetail = {
  product: {
    id: 42,
    barcode: '5000328042732',
    name: 'Quaker Oat So Simple Original',
    brand: 'Quaker',
    quantity_label: '22x27G',
    pack: { value: 594, unit: 'g' },
    source: 'off',
    external_id: '5000328042732',
    name_source: 'asda',
    image_source: 'off',
    has_image: true,
  },
  listings: [
    {
      source: 'off',
      external_id: '5000328042732',
      url: 'https://world.openfoodfacts.org/product/5000328042732',
      raw_name: 'oat so simple',
    },
    {
      source: 'asda',
      external_id: '9346702',
      url: 'https://www.asda.com/groceries/product/9346702',
      raw_name: 'Quaker Oat So Simple Original',
    },
    {
      source: 'waitrose',
      external_id: '271105',
      url: 'https://www.waitrose.com/ecom/products/x/271105',
      raw_name: 'Oat So Simple',
    },
  ],
  prices: [
    // One row per shop, cheapest first, each naming its listing — as the backend
    // guarantees. Waitrose quotes no unit price.
    {
      source: 'waitrose',
      external_id: '271105',
      amount_minor: 450,
      currency: 'GBP',
      unit_price: null,
      observed_at: Date.now(),
    },
    {
      source: 'asda',
      external_id: '9346702',
      amount_minor: 475,
      currency: 'GBP',
      unit_price: { amount_minor: 800, measure: 'KG' },
      observed_at: Date.now() - 2 * 86_400_000,
    },
  ],
  facts: {
    nutrition: {
      basis: '100g',
      serving_size: '40 g',
      energy_kj: 1500,
      energy_kcal: 356,
      fat_g: 6.5,
      saturates_g: 1.2,
      carbohydrate_g: 60,
      sugars_g: 1,
      fibre_g: null,
      protein_g: 11,
      salt_g: 0.1,
      extra: { sodium: 0.04 },
    },
    ingredients: 'Wholegrain oats (95%), sugar',
    allergens: [
      { allergen: 'gluten', presence: 'contains' },
      { allergen: 'nuts', presence: 'may_contain' },
    ],
    dietary: [
      { flag: 'vegan', value: 'no' },
      { flag: 'vegetarian', value: 'yes' },
      { flag: 'palm_oil_free', value: 'maybe' },
    ],
  },
  facts_by_source: [],
  reconciliation: { fields: [] },
  documents: [],
  purchases: [],
};

const hit = (over: Partial<AsdaHit>): AsdaHit => ({
  external_id: '1',
  name: 'A thing',
  brand: null,
  barcode: null,
  quantity_label: null,
  price_label: null,
  price: null,
  image_url: null,
  dietary: [],
  ...over,
});

/** Let the WebView hunt's awaited promises settle. */
const flush = () => new Promise((r) => setTimeout(r));

/** One shop's lookup row, by source — what the template switches on. */
function lookup(page: ProductPage, source: string) {
  return page.finder.shopLookups().find((s) => s.source === source)!;
}

describe('ProductPage', () => {
  afterEach(() => TestBed.resetTestingModule());

  function setup(
    detail: ProductDetail = DETAIL,
    find: ShopFind = { hit: null, from_cache: false, searched: true },
    shops: Partial<Shops> = { available: false },
  ) {
    const api = {
      getProductDetail: vi.fn<(id: number) => Observable<ProductDetail>>(() => of(detail)),
      productImageByIdUrl: (id: number, v?: number) =>
        `/api/products/id/${id}/image${v ? `?v=${v}` : ''}`,
      findAtShop: vi.fn(() => of(find)),
      syncListing: vi.fn(() => of(detail.product)),
      importProduct: vi.fn(() => of(detail.product)),
      rememberShopListings: vi.fn((_s: string, l: unknown[]) => of({ remembered: l.length })),
      // Answers with the same detail but no divergences left (the settled state).
      reconcile: vi.fn(() => of({ ...detail, reconciliation: { fields: [] } })),
      submitFacts: vi.fn(() => of({ ...detail, reconciliation: { fields: [] } })),
      uploadProductImage: vi.fn(() => of(undefined)),
      productImageUrl: (barcode: string) => `/api/products/${barcode}/image`,
    };
    TestBed.configureTestingModule({
      imports: [ProductPage],
      providers: [
        { provide: LifeApi, useValue: api },
        { provide: Shops, useValue: shops },
      ],
    });
    const fixture = TestBed.createComponent(ProductPage);
    fixture.componentRef.setInput('id', '42');
    fixture.detectChanges();
    return { fixture, api, page: fixture.componentInstance };
  }

  it('loads the detail for the routed id and shows the hero image', () => {
    const { api, page } = setup();
    expect(api.getProductDetail).toHaveBeenCalledWith(42);
    expect(page.imageUrl()).toBe('/api/products/id/42/image');
    expect(page.subtitle()).toBe('Quaker · 22x27G');
  });

  it('keeps the product on screen when the one before it answers last', () => {
    const { fixture, api, page } = setup();
    const asked = new Map<number, Subject<ProductDetail>>();
    api.getProductDetail.mockImplementation((id) => {
      const answer = new Subject<ProductDetail>();
      asked.set(id, answer);
      return answer;
    });
    for (const id of ['7', '8']) {
      fixture.componentRef.setInput('id', id);
      fixture.detectChanges();
    }
    const of_ = (id: number) => ({ ...DETAIL, product: { ...DETAIL.product, id } });
    asked.get(8)?.next(of_(8));
    asked.get(7)?.next(of_(7));
    expect(page.detail()?.product.id).toBe(8);
  });

  it('lists shops cheapest first with deep links, skipping the off listing', () => {
    const rows = setup().page.buyRows();
    expect(rows.map((r) => r.label)).toEqual(['Waitrose', 'Asda']);
    expect(rows[0].price).toBe('£4.50');
    expect(rows[0].perUnit).toBeNull();
    expect(rows[0].url).toBe('https://www.waitrose.com/ecom/products/x/271105');
    expect(rows[1].price).toBe('£4.75');
    expect(rows[1].perUnit).toBe('£8.00/KG');
    expect(rows[1].observed).toBe('2 days ago');
  });

  it('links a priceless shop listing and keeps off as attribution only', () => {
    const { page } = setup({
      ...DETAIL,
      prices: [],
    });
    const rows = page.buyRows();
    expect(rows.map((r) => r.label)).toEqual(['Asda', 'Waitrose']);
    expect(rows[0].price).toBeNull();
    expect(page.offUrl()).toBe('https://world.openfoodfacts.org/product/5000328042732');
  });

  it('links the exact listing a price came from, and rows stay uniquely keyed', () => {
    // A shop can list one product twice (two Asda CINs on one EAN). The backend
    // collapses the price to that shop's cheapest listing; the link must follow
    // the price to that listing, and the row keys must stay distinct — keying by
    // the display label would collide and break the @for track.
    const { page } = setup({
      ...DETAIL,
      listings: [
        ...DETAIL.listings,
        {
          source: 'asda',
          external_id: '5511122',
          url: 'https://www.asda.com/groceries/product/5511122',
          raw_name: 'Quaker Oat So Simple (relist)',
        },
      ],
      prices: [
        {
          source: 'asda',
          external_id: '5511122',
          amount_minor: 399,
          currency: 'GBP',
          unit_price: null,
          observed_at: Date.now(),
        },
      ],
    });
    const rows = page.buyRows();
    expect(rows.filter((r) => r.label === 'Asda').length).toBe(1);
    expect(rows[0].url).toBe('https://www.asda.com/groceries/product/5511122');
    expect(new Set(rows.map((r) => r.key)).size).toBe(rows.length);
    // Waitrose has no price here, so it appears once as a plain link.
    expect(rows.find((r) => r.label === 'Waitrose')?.price).toBeNull();
  });

  it('builds the UK panel in order, omitting undeclared rows', () => {
    const rows = setup().page.nutrientRows();
    expect(rows.map((r) => r.label)).toEqual([
      'Energy',
      'Fat',
      'of which saturates',
      'Carbohydrate',
      'of which sugars',
      'Protein',
      'Salt',
    ]);
    expect(rows[0].value).toBe('1500 kJ / 356 kcal');
    expect(rows[1].value).toBe('6.5 g');
    expect(rows[2].sub).toBe(true);
  });

  it('splits allergens by presence and humanizes dietary flags', () => {
    const { page } = setup();
    expect(page.contains()).toEqual(['Gluten']);
    expect(page.mayContain()).toEqual(['Nuts']);
    expect(page.dietary()).toEqual([
      { label: 'Vegan', value: 'no' },
      { label: 'Vegetarian', value: 'yes' },
      { label: 'Palm oil free', value: 'maybe' },
    ]);
  });

  /** A product Open Food Facts knows but no shop lists yet — the state the
   *  "Find at Asda" action exists for. */
  const UNLISTED: ProductDetail = {
    ...DETAIL,
    product: { ...DETAIL.product, barcode: '5063089281581', name: 'Asda ES Balsamic Modena' },
    listings: [DETAIL.listings[0]], // the off listing only
    prices: [],
  };

  // The lookup is offered only when it can answer truthfully:
  it('hides a shop’s lookup once that shop lists the product', () => {
    // DETAIL is listed at both, so neither is worth looking for.
    expect(setup().page.finder.shopLookups()).toEqual([]);
  });

  it('hides every lookup with no barcode — there’d be nothing to match on', () => {
    const detail = { ...UNLISTED, product: { ...UNLISTED.product, barcode: null } };
    expect(setup(detail).page.finder.shopLookups()).toEqual([]);
  });

  it('offers both shops for a barcoded product no shop lists yet', () => {
    expect(
      setup(UNLISTED)
        .page.finder.shopLookups()
        .map((s) => s.label),
    ).toEqual(['Asda', 'Waitrose']);
  });

  it('shows the confirmed match and adds it under its own barcode', () => {
    // The backend hands back the one hit it confirmed by EAN.
    const confirmed = hit({
      external_id: '9020290',
      barcode: '5063089281581',
      name: 'Extra Special Balsamic Vinegar of Modena 250ml',
      price: {
        amount_minor: 800,
        currency: 'GBP',
        unit_price: null,
      },
    });
    const { page, api } = setup(UNLISTED, { hit: confirmed, from_cache: false, searched: true });
    page.finder.find('asda');
    // Asks the backend about this product at this shop; it owns both the cache
    // check and the barcode match (products::asda::match_barcode).
    expect(api.findAtShop).toHaveBeenCalledWith(42, 'asda');
    expect(lookup(page, 'asda').state).toBe('found');
    expect(lookup(page, 'asda').hit?.external_id).toBe('9020290');
    expect(lookup(page, 'asda').fromCache).toBe(false);

    // Attaching hands the backend only the listing's identity — it re-fetches
    // shop-side and re-checks the barcode itself, so no facts are client-supplied.
    page.finder.attachHit(lookup(page, 'asda'));
    expect(api.syncListing).toHaveBeenCalledWith(42, 'asda', '9020290');
    expect(lookup(page, 'asda').state).toBe('idle'); // panel resets; the page reloads
  });

  it('previews the match — picture and pack details — before you commit to Add', () => {
    // "See it first": the found panel renders Asda's own picture and a
    // brand·size subtitle from the hit itself, so the shopper can size up the
    // product without importing it. Straight from the shop URL — no DB write.
    const confirmed = hit({
      external_id: '9020290',
      name: 'Extra Special Balsamic Vinegar of Modena 250ml',
      brand: 'Asda Extra Special',
      quantity_label: '250ml',
      image_url: 'https://s7g10.scene7.com/is/image/asda/9020290?$ProdList$',
    });
    const { fixture, page } = setup(UNLISTED, {
      hit: confirmed,
      from_cache: false,
      searched: true,
    });
    page.finder.find('asda');
    expect(page.finder.hitSubtitle(lookup(page, 'asda').hit!)).toBe('Asda Extra Special · 250ml');
    fixture.detectChanges();
    const el = fixture.nativeElement as HTMLElement;
    const img = el.querySelector<HTMLImageElement>('.match-img');
    expect(img?.getAttribute('src')).toBe(confirmed.image_url);
    expect(el.querySelector('.match')?.textContent).toContain('250ml');
  });

  it('falls back to the verified tick when a match has no picture', () => {
    const confirmed = hit({ external_id: '7', name: 'Pictureless thing', image_url: null });
    const { fixture, page } = setup(UNLISTED, {
      hit: confirmed,
      from_cache: false,
      searched: true,
    });
    page.finder.find('asda');
    fixture.detectChanges();
    const el = fixture.nativeElement as HTMLElement;
    expect(el.querySelector('.match-img')).toBeNull();
    expect(el.querySelector('.match .ok')).not.toBeNull();
    // Nothing to size up, so nothing shown.
    expect(page.finder.hitSubtitle(lookup(page, 'asda').hit!)).toBe('');
  });

  it('refreshes a shop row only when asked, by the listing it names', () => {
    const { page, api } = setup();
    const asda = page.buyRows().find((r) => r.label === 'Asda')!;
    expect(api.syncListing).not.toHaveBeenCalled(); // nothing on load — no timer
    page.finder.refresh(asda);
    expect(api.syncListing).toHaveBeenCalledWith(42, 'asda', '9346702');
  });

  it('reports an honest "not stocked" rather than offering a look-alike', () => {
    // No confirmed hit: the backend checked every result and none carried this
    // EAN. That's a real answer, and it must read as one — not as an error, and
    // never as a nearest-name suggestion.
    const { page } = setup(UNLISTED, { hit: null, from_cache: false, searched: true });
    page.finder.find('asda');
    expect(lookup(page, 'asda').state).toBe('none');
    expect(lookup(page, 'asda').hit).toBeNull();
  });

  it('says so when the answer came from memory rather than the shop', () => {
    // A cache hit is still a real match, but the page shouldn't pretend it just
    // asked Asda — and a remembered hit carries no price, by design.
    const remembered = hit({
      external_id: '9020290',
      barcode: '5063089281581',
      name: 'Extra Special Balsamic Vinegar of Modena 250ml',
      price_label: null,
    });
    const { page } = setup(UNLISTED, { hit: remembered, from_cache: true, searched: false });
    page.finder.find('asda');
    expect(lookup(page, 'asda').state).toBe('found');
    expect(lookup(page, 'asda').fromCache).toBe(true);
  });

  it('distinguishes a failed search from an empty one', () => {
    const api = {
      getProductDetail: vi.fn(() => of(UNLISTED)),
      productImageByIdUrl: () => '',
      findAtShop: vi.fn(() => throwError(() => new HttpErrorResponse({ status: 0 }))),
    };
    TestBed.configureTestingModule({
      imports: [ProductPage],
      providers: [{ provide: LifeApi, useValue: api }],
    });
    const fixture = TestBed.createComponent(ProductPage);
    fixture.componentRef.setInput('id', '42');
    fixture.detectChanges();
    fixture.componentInstance.finder.find('asda');
    expect(lookup(fixture.componentInstance, 'asda').state).toBe('error');
  });

  // --- A shop only the app can see ---

  const CANDIDATES = [
    { external_id: '271100', name: 'Balsamic Vinegar 500ml', image_url: 'https://x/1.jpg' },
    {
      external_id: '271105',
      name: 'Balsamic Vinegar of Modena 250ml',
      image_url: 'https://x/2.jpg',
    },
  ];

  /** The Waitrose SUMMARY record for a lineNumber, as the WebView returns it. */
  const waitroseProduct = (externalId: string, barcodes: string[]): ShopProduct => ({
    source: 'waitrose',
    external_id: externalId,
    name: 'Waitrose Balsamic Vinegar of Modena',
    brand: 'Waitrose',
    barcodes,
    quantity_label: '250ml',
    image_url: 'https://ecom-su-static-prod.wtrecom.com/x.jpg',
    display_price: { amount: 2.65, currencyCode: 'GBP' },
    display_price_label: '£2.65',
    categories: [],
  });

  /** In the app, with a WebView that answers the search and each product fetch. */
  function setupApp(products: Record<string, string[]>) {
    const shops = {
      available: true,
      search: vi.fn(() => Promise.resolve(CANDIDATES)),
      fetchProduct: vi.fn((_p: unknown, id: string) =>
        Promise.resolve(waitroseProduct(id, products[id] ?? [])),
      ),
    };
    return setup(UNLISTED, { hit: null, from_cache: false, searched: false }, shops);
  }

  it('says it hasn’t looked, rather than reporting an absence it never checked', async () => {
    // A browser can't reach a bot-walled shop. "We haven't checked" and "they
    // don't carry it" are opposite claims, and only one of them is true here.
    const { page } = setup(UNLISTED, { hit: null, from_cache: false, searched: false });
    page.finder.find('waitrose');
    await flush();
    expect(lookup(page, 'waitrose').state).toBe('unknown');
  });

  it('walks the shop’s own results in the app until one carries our barcode', async () => {
    const { page, api } = setupApp({
      '271100': ['5000169000000'], // a look-alike: right shelf, wrong product
      '271105': ['5063089281581'], // ours
    });
    page.finder.find('waitrose');
    await flush();
    const row = lookup(page, 'waitrose');
    expect(row.state).toBe('found');
    expect(row.hit?.external_id).toBe('271105');
    expect(row.hit?.price_label).toBe('£2.65');
    expect(row.checked).toBe(2); // both were read; the second matched
    // Matching is the barcode's job, never the shop's ranking — the first hit
    // was the better-ranked one and it is not what we took.
    // What is remembered: our barcode filed on the page that carries it, and the
    // look-alike under its own barcode, never ours.
    expect(api.rememberShopListings).toHaveBeenCalledWith('waitrose', [
      expect.objectContaining({ external_id: '271105', barcode: '5063089281581' }),
    ]);
    expect(api.rememberShopListings).toHaveBeenCalledWith('waitrose', [
      expect.objectContaining({ external_id: '271100', barcode: '5000169000000' }),
    ]);
  });

  it('matches a barcode the shop pads differently, as the one GTIN it is', async () => {
    // A 14-digit GTIN-14 with a leading zero is the same product as our 13.
    const { page } = setupApp({ '271105': ['05063089281581'] });
    page.finder.find('waitrose');
    await flush();
    expect(lookup(page, 'waitrose').state).toBe('found');
  });

  it('reports every listing the hunt passed over, not just the one that matched', async () => {
    // The point of a hunt that costs a page load each: the pages we read are
    // worth keeping, so the next hunt — for this product or any other — is free.
    const { page, api } = setupApp({ '271100': ['5000169000000'], '271105': ['5063089281581'] });
    page.finder.find('waitrose');
    await flush();
    const reported = api.rememberShopListings.mock.calls.flatMap(
      (c: unknown[]) => c[1] as { external_id: string; barcode: string | null }[],
    );
    // Each listing is reported twice — once from the search, which knows no
    // barcode, and again once its page has been read. The backend keeps the
    // fuller sighting (COALESCE), so what matters is that the barcode was sent
    // at all, not which report carried it.
    const barcodesFor = (id: string) =>
      reported.filter((l) => l.external_id === id).map((l) => l.barcode);
    expect(barcodesFor('271100')).toContain('5000169000000');
    // And the matching one is filed under the barcode we asked about, so the
    // next lookup for it hits memory instead of walking the shop again.
    expect(barcodesFor('271105')).toContain('5063089281581');
  });

  it('adds a bridge-found listing from the record it already fetched, price and all', async () => {
    // The server can't re-read this shop, so what the phone saw IS the import —
    // and the price rides along, or a second shop could never be compared.
    const { page, api } = setupApp({ '271105': ['5063089281581'] });
    page.finder.find('waitrose');
    await flush();
    page.finder.attachHit(lookup(page, 'waitrose'));
    expect(api.importProduct).toHaveBeenCalledWith({
      source: 'waitrose',
      external_id: '271105',
      name: 'Waitrose Balsamic Vinegar of Modena',
      brand: 'Waitrose',
      quantity_label: '250ml',
      barcode: '5063089281581',
      image_url: 'https://ecom-su-static-prod.wtrecom.com/x.jpg',
      price: {
        amount_minor: 265,
        currency: 'GBP',
        unit_price: null,
      },
    });
    expect(api.syncListing).not.toHaveBeenCalled(); // the server can't fetch it
  });

  it('says a signed-out shop is signed out, and signs in and retries on request', async () => {
    // Signed out, Waitrose mints no token and every product fetch fails; that is
    // not "are you online?", and the fix is one tap away.
    const shops = {
      available: true,
      search: vi.fn(() => Promise.resolve(CANDIDATES)),
      fetchProduct: vi.fn(() => Promise.reject(new ShopSignedOut('no token'))),
      connect: vi.fn(() => Promise.resolve()),
    };
    const { page, api } = setup(UNLISTED, { hit: null, from_cache: false, searched: false }, shops);
    page.finder.find('waitrose');
    await flush();
    expect(lookup(page, 'waitrose').state).toBe('signedOut');

    page.finder.signIn('waitrose');
    await flush();
    expect(shops.connect).toHaveBeenCalledWith(WAITROSE);
    expect(api.findAtShop).toHaveBeenCalledTimes(2);
  });

  it('says how many it checked when a hunt finds nothing', async () => {
    // "None of these" is not "not in the catalogue", and the copy has to be
    // able to tell the difference.
    const { page } = setupApp({ '271100': ['1'], '271105': ['2'] });
    page.finder.find('waitrose');
    await flush();
    expect(lookup(page, 'waitrose').state).toBe('none');
    expect(lookup(page, 'waitrose').checked).toBe(2);
  });

  it('offers a refresh only where this device can actually re-read the shop', () => {
    // Asda is the server's to re-read from anywhere; a bot-walled shop's button
    // is absent in a browser rather than present and failing.
    const browser = setup().page;
    expect(browser.finder.canRefresh('asda')).toBe(true);
    expect(browser.finder.canRefresh('waitrose')).toBe(false);
  });

  it('re-reads a bot-walled shop through the app and re-imports what it says', async () => {
    const shops = {
      available: true,
      search: vi.fn(),
      fetchProduct: vi.fn(() => Promise.resolve(waitroseProduct('271105', ['5000328042732']))),
    };
    const { page, api } = setup(DETAIL, { hit: null, from_cache: false, searched: false }, shops);
    expect(page.finder.canRefresh('waitrose')).toBe(true);
    page.finder.refresh(page.buyRows().find((r) => r.label === 'Waitrose')!);
    await flush();
    expect(api.importProduct).toHaveBeenCalledWith(
      expect.objectContaining({ source: 'waitrose', external_id: '271105' }),
    );
  });

  /** Mount the page with an API that fails the detail load with `err`. */
  function setupFailing(err: unknown, id = '42') {
    const api = {
      getProductDetail: vi.fn(() => throwError(() => err)),
      productImageByIdUrl: () => '',
    };
    TestBed.configureTestingModule({
      imports: [ProductPage],
      providers: [{ provide: LifeApi, useValue: api }],
    });
    const fixture = TestBed.createComponent(ProductPage);
    fixture.componentRef.setInput('id', id);
    fixture.detectChanges();
    return { page: fixture.componentInstance, api };
  }

  it('says the product is missing on a 404 — never blames the connection', () => {
    const { page } = setupFailing(new HttpErrorResponse({ status: 404 }));
    expect(page.error()).toBe(true);
    expect(page.loading()).toBe(false);
    expect(page.errorText()).toBe('That product isn’t in the catalogue.');
  });

  it('blames the connection only when actually offline', () => {
    // withFetch() reports a dropped connection as status 0.
    const { page } = setupFailing(new HttpErrorResponse({ status: 0 }));
    expect(page.errorText()).toContain('offline');
  });

  it('distinguishes a server fault from a missing product', () => {
    const { page } = setupFailing(new HttpErrorResponse({ status: 500 }));
    expect(page.errorText()).toBe('The server couldn’t load this product.');
  });

  it('rejects a junk id without asking the server about it', () => {
    const { page, api } = setupFailing(new HttpErrorResponse({ status: 404 }), 'not-a-number');
    expect(api.getProductDetail).not.toHaveBeenCalled();
    expect(page.error()).toBe(true);
    expect(page.errorText()).toBe('That product link isn’t valid.');
  });

  // --- Reconciliation (approve where sources disagree) ---

  const DIVERGENT: ProductDetail = {
    ...DETAIL,
    reconciliation: {
      fields: [
        {
          field: 'brand',
          label: 'Brand',
          current: 'OFF Brand',
          candidates: [{ source: 'asda', value: 'Asda Brand' }],
        },
        {
          field: 'quantity_label',
          label: 'Pack size',
          current: '250ML',
          candidates: [{ source: 'asda', value: '250ml' }],
        },
      ],
    },
  };

  it('shows nothing to review when the sources agree', () => {
    const { fixture } = setup(); // DETAIL has an empty reconciliation
    const el = fixture.nativeElement as HTMLElement;
    expect(el.querySelector('.reconcile')).toBeNull();
  });

  it('surfaces each disagreeing field with the current value and each source’s', () => {
    const { fixture, page } = setup(DIVERGENT);
    const el = fixture.nativeElement as HTMLElement;
    const panel = el.querySelector('.reconcile');
    expect(panel).not.toBeNull();
    expect(panel?.textContent).toContain('Brand');
    // Both the pack-size disagreement (the real 250ML vs 250ml case) and its
    // candidate are on offer.
    expect(panel?.textContent).toContain('250ML');
    expect(panel?.textContent).toContain('250ml');
    expect(page.reconFields().length).toBe(2);
  });

  it('applies a per-field decision: adopt one, keep the other', () => {
    const { api, page } = setup(DIVERGENT);
    page.setChoice('brand', 'asda'); // adopt Asda's brand
    // quantity_label left untouched → defaults to keep
    page.applyReconcile();
    expect(api.reconcile).toHaveBeenCalledWith(42, [
      { field: 'brand', choice: 'asda' },
      { field: 'quantity_label', choice: 'keep' },
    ]);
  });

  it('reloads the picture after adopting a shop’s, whose URL does not change', () => {
    const { page } = setup({
      ...DETAIL,
      reconciliation: {
        fields: [
          {
            field: 'picture',
            label: 'Picture',
            current: null,
            candidates: [{ source: 'asda', value: 'https://asda.example/p.jpg' }],
          },
        ],
      },
    });
    const before = page.imageUrl();
    page.setChoice('picture', 'asda');
    page.applyReconcile();
    expect(page.imageUrl()).not.toBe(before);
  });

  it('defaults every field to keep, so applying without a pick changes nothing', () => {
    const { api, page } = setup(DIVERGENT);
    page.applyReconcile();
    expect(api.reconcile).toHaveBeenCalledWith(42, [
      { field: 'brand', choice: 'keep' },
      { field: 'quantity_label', choice: 'keep' },
    ]);
  });

  it('surfaces source-picked facts (nutrition, ingredients) through the same grammar', () => {
    const withFacts: ProductDetail = {
      ...DETAIL,
      reconciliation: {
        fields: [
          {
            field: 'nutrition',
            label: 'Nutrition',
            current: '61 kcal · fat 3g (per 100ml)',
            candidates: [{ source: 'off', value: '59 kcal · fat 2.9g (per 100ml)' }],
          },
          {
            field: 'ingredients',
            label: 'Ingredients',
            current: 'Water, Oats 10%',
            candidates: [{ source: 'off', value: 'Oat base (water, oats)' }],
          },
        ],
      },
    };
    const { fixture, api, page } = setup(withFacts);
    const el = fixture.nativeElement as HTMLElement;
    const panel = el.querySelector('.reconcile');
    expect(panel?.textContent).toContain('Nutrition');
    expect(panel?.textContent).toContain('Ingredients');
    expect(page.reconFields().length).toBe(2);
    // Pick OFF's nutrition; leave ingredients on keep.
    page.setChoice('nutrition', 'off');
    page.applyReconcile();
    expect(api.reconcile).toHaveBeenCalledWith(42, [
      { field: 'nutrition', choice: 'off' },
      { field: 'ingredients', choice: 'keep' },
    ]);
  });

  it('renders the picture divergence as thumbnails and adopts a source picture', () => {
    const withPicture: ProductDetail = {
      ...DETAIL,
      reconciliation: {
        fields: [
          {
            field: 'picture',
            label: 'Picture',
            current: 'off', // provenance of the picture we hold
            candidates: [{ source: 'asda', value: 'https://asda.example/x.jpg' }],
          },
        ],
      },
    };
    const { fixture, api, page } = setup(withPicture);
    const el = fixture.nativeElement as HTMLElement;
    const panel = el.querySelector('.reconcile');
    expect(panel?.textContent).toContain('Picture');
    // Two thumbnails: the current one we hold (keep option) and Asda's candidate.
    // The candidate is shown as an image, never as raw URL text.
    const srcs = [...(panel?.querySelectorAll('.pic-thumb') ?? [])].map(
      (i) => (i as HTMLImageElement).src,
    );
    expect(srcs).toContain('https://asda.example/x.jpg');
    expect(srcs.some((s) => s.includes('/api/products/id/42/image'))).toBe(true);
    expect(panel?.textContent).not.toContain('https://asda.example/x.jpg');
    // Adopt Asda's picture.
    page.setChoice('picture', 'asda');
    page.applyReconcile();
    expect(api.reconcile).toHaveBeenCalledWith(42, [{ field: 'picture', choice: 'asda' }]);
  });

  it('surfaces per-source provenance where safety-critical facts disagree', () => {
    const withProv: ProductDetail = {
      ...DETAIL,
      facts_by_source: [
        {
          source: 'asda',
          facts: {
            nutrition: null,
            ingredients: null,
            allergens: [{ allergen: 'milk', presence: 'contains' }],
            dietary: [{ flag: 'vegan', value: 'no' }],
          },
        },
        {
          source: 'off',
          facts: {
            nutrition: null,
            ingredients: null,
            allergens: [],
            dietary: [{ flag: 'vegan', value: 'maybe' }],
          },
        },
      ],
    };
    const { fixture, page } = setup(withProv);
    const prov = page.factProvenance();
    // Vegan differs (no vs maybe); milk is declared by Asda only.
    expect(prov.some((c) => c.label === 'Vegan')).toBe(true);
    expect(prov.some((c) => c.label.startsWith('Allergen: Milk'))).toBe(true);
    const el = fixture.nativeElement as HTMLElement;
    expect(el.querySelector('.provenance')?.textContent).toContain('Sources differ');
  });

  it('shows no provenance when the sources agree', () => {
    const agree: ProductDetail = {
      ...DETAIL,
      facts_by_source: [
        {
          source: 'asda',
          facts: {
            nutrition: null,
            ingredients: null,
            allergens: [{ allergen: 'milk', presence: 'contains' }],
            dietary: [{ flag: 'vegan', value: 'no' }],
          },
        },
        {
          source: 'off',
          facts: {
            nutrition: null,
            ingredients: null,
            allergens: [{ allergen: 'milk', presence: 'contains' }],
            dietary: [{ flag: 'vegan', value: 'no' }],
          },
        },
      ],
    };
    const { page } = setup(agree);
    expect(page.factProvenance()).toEqual([]);
  });

  it('lets you type our own name — a user-owned correction when every shop is wrong', () => {
    const { api, page } = setup();
    page.startEditName();
    expect(page.nameDraft()).toBe('Quaker Oat So Simple Original'); // prefilled from current
    page.nameDraft.set('  Oatly Barista  ');
    page.saveName();
    expect(api.reconcile).toHaveBeenCalledWith(42, [
      { field: 'name', choice: 'user', value: 'Oatly Barista' }, // trimmed
    ]);
  });

  it('won’t save an empty name', () => {
    const { api, page } = setup();
    page.startEditName();
    page.nameDraft.set('   ');
    page.saveName();
    expect(api.reconcile).not.toHaveBeenCalled();
  });

  it('lets you type our own brand + pack — the shop-casing fix ("250ML" → "250ml")', () => {
    const { api, page } = setup();
    page.startEditDetails();
    expect(page.brandDraft()).toBe('Quaker'); // prefilled from current
    expect(page.packDraft()).toBe('22x27G');
    page.brandDraft.set('  Oatly  ');
    page.packDraft.set('  250ml  ');
    page.saveDetails();
    expect(api.reconcile).toHaveBeenCalledWith(42, [
      { field: 'brand', choice: 'user', value: 'Oatly' }, // trimmed
      { field: 'quantity_label', choice: 'user', value: '250ml' },
    ]);
  });

  it('only sends the field you actually changed', () => {
    const { api, page } = setup();
    page.startEditDetails();
    page.packDraft.set('250ml'); // brand left as-is
    page.saveDetails();
    expect(api.reconcile).toHaveBeenCalledWith(42, [
      { field: 'quantity_label', choice: 'user', value: '250ml' },
    ]);
  });

  it('changes nothing when neither detail was touched', () => {
    const { api, page } = setup();
    page.startEditDetails();
    page.saveDetails();
    expect(api.reconcile).not.toHaveBeenCalled();
    expect(page.editingDetails()).toBe(false); // just closes
  });

  it('hides the Asda full-details action outside the app (no shop bridge)', () => {
    const { fixture, page } = setup(); // shops.available === false by default
    expect(page.canGetAsdaFacts()).toBe(false); // even though DETAIL has an Asda listing
    const el = fixture.nativeElement as HTMLElement;
    expect(el.querySelector('.asda-facts')).toBeNull();
  });

  it('offers Asda full details in the app and stores the fetched blob', async () => {
    const fetchFacts = vi.fn(() =>
      Promise.resolve({ ean: '5000328042732', blob: '{"calculatedNutrition":[]}' }),
    );
    const { api, page } = setup(DETAIL, undefined, { available: true, fetchFacts });

    expect(page.canGetAsdaFacts()).toBe(true);
    page.getAsdaFacts();
    await new Promise((r) => setTimeout(r)); // flush the fetch → submit chain

    // Fetched by the product's own Asda listing (CIN 9346702), parsed server-side.
    expect(fetchFacts).toHaveBeenCalledWith(expect.objectContaining({ id: 'asda' }), '9346702');
    expect(api.submitFacts).toHaveBeenCalledWith(42, {
      source: 'asda',
      ean: '5000328042732',
      blob: '{"calculatedNutrition":[]}',
    });
    expect(page.fetchingFacts()).toBe(false);
  });

  it('reads as a refresh, with when, once the Asda page is already stored', () => {
    const withDoc = {
      ...DETAIL,
      documents: [
        { source: 'asda', kind: 'page', fetched_at: Date.now(), bytes: 1200 },
      ] satisfies SourceDocument[],
    };
    const { fixture, page } = setup(withDoc, undefined, {
      available: true,
      fetchFacts: vi.fn(),
    });
    expect(page.asdaFactsDoc()).toBeTruthy();
    expect(page.asdaFactsAge()).toBe('today');
    const el = fixture.nativeElement as HTMLElement;
    expect(el.querySelector('.asda-facts')?.textContent).toContain('Refresh');
    expect(el.querySelector('.asda-facts-age')?.textContent).toContain('stored today');
  });

  it('shows what was paid, with the pack it was paid for', () => {
    // Without the pack, £3.30 cannot be compared with £3.30 — that is the whole
    // reason the quantity is captured at buy-time.
    const withPaid = {
      ...DETAIL,
      purchases: [
        {
          id: 1,
          item_id: null,
          product_id: 42,
          barcode: '5000328042732',
          name: 'Oats',
          shop: 'Waitrose',
          amount_minor: 330,
          currency: 'GBP',
          quantity: 594,
          unit: 'g',
          unit_price: { amount_minor: 715, measure: 'KG' },
          bought_at: Date.parse('2026-08-30T10:00:00Z'),
          warranty_months: null,
          warranty_until: null,
        },
      ],
    } satisfies ProductDetail;
    const { fixture, page } = setup(withPaid);
    expect(page.paidRows()).toHaveLength(1);
    expect(page.paidRows()[0].price).toBe('£3.30');
    // The rate leads: it is the comparable number, and the pack only says what
    // the rate is of.
    expect(page.paidRows()[0].pack).toBe('£7.15/KG · 594 g');
    const el = fixture.nativeElement as HTMLElement;
    expect(el.textContent).toContain('What you paid');
  });

  it('sends the picked picture and re-reads, so a first picture becomes visible', () => {
    // The re-read is the part worth pinning: `has_image` is false for a product
    // that had none, so without refetching the <img> stays hidden and a
    // successful upload reads as a failure.
    const { api, page } = setup();
    const file = new File(['x'], 'p.jpg', { type: 'image/jpeg' });
    const input = document.createElement('input');
    Object.defineProperty(input, 'files', { value: [file] });
    page.pickImage({ target: input } as unknown as Event);
    expect(api.uploadProductImage).toHaveBeenCalledWith('5000328042732', file);
    expect(api.getProductDetail).toHaveBeenCalledTimes(2);
    expect(page.savingImage()).toBe(false);
  });

  it('clears the file input, so the same photo can be picked again after a failure', () => {
    // Picking the same file twice fires no change event unless the value is
    // cleared — so a retry with the same photo would silently do nothing, which
    // looks exactly like the upload being ignored.
    const { page } = setup();
    const file = new File(['x'], 'p.jpg', { type: 'image/jpeg' });
    const input = document.createElement('input');
    Object.defineProperty(input, 'files', { value: [file] });
    // A text input, so it can hold a value for pickImage() to clear.
    input.value = 'p.jpg';
    page.pickImage({ target: input } as unknown as Event);
    expect(input.value).toBe('');
  });

  it('refuses a picture over the cap, or not a picture, before uploading it', () => {
    // The same cap the thumbnail picker enforces: a phone pays for the upload
    // the server would refuse anyway.
    const { api, page } = setup();
    for (const file of [
      new File([new Uint8Array(5 * 1024 * 1024 + 1)], 'big.jpg', { type: 'image/jpeg' }),
      new File(['%PDF'], 'manual.pdf', { type: 'application/pdf' }),
    ]) {
      const input = document.createElement('input');
      Object.defineProperty(input, 'files', { value: [file] });
      page.pickImage({ target: input } as unknown as Event);
    }
    expect(api.uploadProductImage).not.toHaveBeenCalled();
  });

  it('does nothing when the picker is dismissed without a file', () => {
    const { api, page } = setup();
    const input = document.createElement('input');
    Object.defineProperty(input, 'files', { value: [] });
    page.pickImage({ target: input } as unknown as Event);
    expect(api.uploadProductImage).not.toHaveBeenCalled();
  });

  it('says nothing about what was paid when nothing was recorded', () => {
    // The common case for a long while: the section must not appear as an empty
    // heading, which reads as "no purchases exist" rather than "none recorded".
    const { fixture, page } = setup(DETAIL);
    expect(page.paidRows()).toHaveLength(0);
    const el = fixture.nativeElement as HTMLElement;
    expect(el.textContent).not.toContain('What you paid');
  });
});
