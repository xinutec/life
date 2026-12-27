import { TestBed } from '@angular/core/testing';
import { MAT_BOTTOM_SHEET_DATA, MatBottomSheetRef } from '@angular/material/bottom-sheet';
import { MatDialog } from '@angular/material/dialog';
import { Subject, of } from 'rxjs';
import { describe, expect, it, vi } from 'vitest';

import { Feedback } from '../../shared/feedback';
import { LifeApi } from '../../life-api';
import { ShoppingDoc, ShoppingStore } from '../../sync/shopping-store';
import { ShoppingItemSheet } from './shopping-item-sheet';

const doc = (over: Partial<ShoppingDoc>): ShoppingDoc => ({
  ulid: 'u1',
  id: 1,
  name: 'Yoghurt',
  quantity: 2,
  unit: 'pots',
  barcode: null,
  category: 'food',
  product_id: null,
  done: false,
  rev: 1,
  ...over,
});

/**
 * Includes the zoneless scan-prefill case: a scan sets form fields inside an
 * async dialog-close → HTTP callback, and only signals make the view update.
 */
describe('ShoppingItemSheet', () => {
  function setup(
    opts: { scanned?: string | null; data?: { ulid: string } | null; items?: ShoppingDoc[] } = {},
  ) {
    const dialog = { open: vi.fn(() => ({ afterClosed: () => of(opts.scanned ?? null) })) };
    const api = {
      lookupProduct: vi.fn(() =>
        of({
          id: 42,
          barcode: opts.scanned,
          name: 'Nomadic',
          brand: 'Lassi',
          quantity_label: null,
          has_image: false,
        }),
      ),
      productImageUrl: (b: string) => `/api/products/${b}/image`,
      markLowByIdentity: vi.fn(() => of(undefined)),
    };
    const store = {
      items$: of(opts.items ?? []),
      add: vi.fn().mockResolvedValue('new-ulid'),
      patch: vi.fn().mockResolvedValue(undefined),
    };
    const ref = { dismiss: vi.fn() };
    TestBed.configureTestingModule({
      imports: [ShoppingItemSheet],
      providers: [
        { provide: LifeApi, useValue: api },
        { provide: ShoppingStore, useValue: store },
        { provide: MatBottomSheetRef, useValue: ref },
        { provide: MAT_BOTTOM_SHEET_DATA, useValue: opts.data ?? null },
        { provide: Feedback, useValue: { notify: vi.fn(), error: vi.fn() } },
      ],
    });
    // The sheet imports MatDialogModule, which re-provides the real MatDialog at
    // the component injector — overrideProvider forces our stub at every level.
    TestBed.overrideProvider(MatDialog, { useValue: dialog });
    return { fixture: TestBed.createComponent(ShoppingItemSheet), store, ref, api };
  }

  it('fills the barcode field and prefills the name from the scanned product', async () => {
    const { fixture } = setup({ scanned: '5029617001045' });
    fixture.autoDetectChanges();
    fixture.componentInstance.scan();
    await fixture.whenStable();

    expect(fixture.componentInstance.barcode()).toBe('5029617001045');
    expect(fixture.componentInstance.name()).toBe('Nomadic');
    // The lookup also linked the row to the catalog product it found.
    expect(fixture.componentInstance.productId()).toBe(42);

    // Rendered view reflects it (this is what the zoneless bug broke).
    const input = (fixture.nativeElement as HTMLElement).querySelector<HTMLInputElement>(
      'input[inputmode="numeric"]',
    )!;
    expect(input.value).toBe('5029617001045');
  });

  /** The form, with each lookup's answer held until the test gives it. */
  function lookups() {
    const { fixture, api } = setup();
    const answers: Subject<{ id: number; name: string }>[] = [];
    api.lookupProduct.mockImplementation(() => {
      const answer = new Subject<{ id: number; name: string }>();
      answers.push(answer);
      return answer as never;
    });
    return { form: fixture.componentInstance, answers };
  }

  it('links the barcode scanned last to its own product, whichever lookup answers last', () => {
    const { form, answers } = lookups();
    for (const code of ['5029617001045', '5000328042732']) {
      form.barcode.set(code);
      form.lookup();
    }
    answers[1].next({ id: 2, name: 'Oats' });
    answers[0].next({ id: 1, name: 'Nomadic' });
    expect(form.productId()).toBe(2);
    expect(form.name()).toBe('Oats');
    expect(form.lookingUp()).toBe(false);
  });

  it('ends a lookup when another barcode is typed', () => {
    const { form, answers } = lookups();
    form.barcode.set('5029617001045');
    form.lookup();
    expect(form.lookingUp()).toBe(true);
    form.barcodeChanged('5000328042732');
    expect(form.lookingUp()).toBe(false);
    answers[0].next({ id: 1, name: 'Nomadic' });
    expect(form.productId()).toBeNull();
  });

  it('leaves the form untouched when the scan is cancelled', async () => {
    const { fixture } = setup({ scanned: null });
    fixture.autoDetectChanges();
    fixture.componentInstance.scan();
    await fixture.whenStable();
    expect(fixture.componentInstance.barcode()).toBe('');
    expect(fixture.componentInstance.name()).toBe('');
  });

  it('add mode: saves and stays open with cleared fields', () => {
    const { fixture, store, ref } = setup();
    const c = fixture.componentInstance;
    c.name.set(' Milk ');
    c.quantity.set(1);
    c.save();
    expect(store.add).toHaveBeenCalledWith({
      name: 'Milk',
      quantity: 1,
      unit: null,
      barcode: null,
      category: 'food',
      product_id: null,
    });
    expect(ref.dismiss).not.toHaveBeenCalled();
    expect(c.name()).toBe('');
    expect(c.quantity()).toBeNull();
  });

  it('add mode: tells the server the row may name something stocked', () => {
    // Putting a thing on the list IS "I am running out of it". The
    // matching is the server's — the Buy screen never loads the catalogue — so
    // what this asserts is that the identity leaves the client at all.
    const { fixture, api } = setup();
    const c = fixture.componentInstance;
    c.name.set(' Milk ');
    c.save();
    expect(api.markLowByIdentity).toHaveBeenCalledWith({
      name: 'Milk',
      barcode: null,
      product_id: null,
    });
  });

  it('add mode: ignores an empty name', () => {
    const { fixture, store } = setup();
    fixture.componentInstance.save();
    expect(store.add).not.toHaveBeenCalled();
  });

  it('edit mode: pre-fills from the doc and Save patches + closes', () => {
    const item = doc({ ulid: 'u7', name: 'Beans', quantity: 3, unit: 'tins' });
    const { fixture, store, ref } = setup({ data: { ulid: 'u7' }, items: [item] });
    const c = fixture.componentInstance;
    expect(c.editing).toBe(true);
    expect(c.name()).toBe('Beans');
    c.quantity.set(4);
    c.save();
    expect(store.patch).toHaveBeenCalledWith('u7', {
      name: 'Beans',
      quantity: 4,
      unit: 'tins',
      barcode: null,
      category: 'food',
      product_id: null,
    });
    expect(ref.dismiss).toHaveBeenCalled();
  });
});
