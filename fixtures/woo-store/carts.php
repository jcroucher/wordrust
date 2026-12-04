<?php
/**
 * Golden totals (E16d-02, M9 DoD 9.4): 50 carts priced by WooCommerce
 * itself. Each is seeded, so the set is the same every run: one to four
 * lines, up to two coupons, an address, and one of the shipping rates on
 * offer. Writes /out/carts.json: per cart the input and WooCommerce's
 * totals, per line, per tax rate.
 */

WC()->frontend_includes();
WC()->session = new WC_Session_Handler();
WC()->session->init();
WC()->customer = new WC_Customer( 0, true );
WC()->cart = new WC_Cart();

$skus = array( 'MUG', 'BOOK', 'POSTER', 'LAMP', 'GIFT', 'TEE-S', 'TEE-M', 'TEE-L' );
$codes = array( 'pct10', 'cart5', 'line2', 'freeship', 'pct15nosale', 'solo20' );
$addresses = array(
	array( 'AU', 'QLD', '4000' ),
	array( 'AU', 'NSW', '2000' ),
	array( 'US', 'CA', '90210' ),
	array( 'US', 'NY', '10001' ),
	array( 'NZ', '', '6011' ),
	array( 'GB', '', 'SW1A 1AA' ),
);

mt_srand( 20261027 );
$carts = array();
for ( $i = 1; $i <= 50; $i++ ) {
	WC()->cart->empty_cart();
	WC()->cart->remove_coupons();
	wc_clear_notices();
	$addr = $addresses[ mt_rand( 0, count( $addresses ) - 1 ) ];
	WC()->customer->set_shipping_location( $addr[0], $addr[1], $addr[2] );
	WC()->customer->set_billing_location( $addr[0], $addr[1], $addr[2] );
	$lines = array();
	$n = mt_rand( 1, 4 );
	for ( $l = 0; $l < $n; $l++ ) {
		$sku = $skus[ mt_rand( 0, count( $skus ) - 1 ) ];
		$qty = mt_rand( 1, 5 );
		$id = wc_get_product_id_by_sku( $sku );
		$p = wc_get_product( $id );
		if ( $p->is_type( 'variation' ) ) {
			WC()->cart->add_to_cart( $p->get_parent_id(), $qty, $id, $p->get_variation_attributes() );
		} else {
			WC()->cart->add_to_cart( $id, $qty );
		}
		$lines[] = array( 'sku' => $sku, 'qty' => $qty );
	}
	$asked = array();
	$k = mt_rand( 0, 2 );
	for ( $c = 0; $c < $k; $c++ ) {
		$code = $codes[ mt_rand( 0, count( $codes ) - 1 ) ];
		$asked[] = $code;
		WC()->cart->apply_coupon( $code );
	}
	wc_clear_notices();
	WC()->cart->calculate_shipping();
	$packages = WC()->shipping()->get_packages();
	$rates = isset( $packages[0]['rates'] ) ? array_keys( $packages[0]['rates'] ) : array();
	$chosen = $rates ? $rates[ mt_rand( 0, count( $rates ) - 1 ) ] : null;
	WC()->session->set( 'chosen_shipping_methods', $chosen ? array( $chosen ) : array() );
	WC()->cart->calculate_totals();

	$out_lines = array();
	foreach ( WC()->cart->get_cart() as $item ) {
		$p = $item['data'];
		$out_lines[] = array(
			'sku' => $p->get_sku(),
			'qty' => $item['quantity'],
			'line_subtotal' => wc_format_decimal( $item['line_subtotal'], 2 ),
			'line_subtotal_tax' => wc_format_decimal( $item['line_subtotal_tax'], 2 ),
			'line_total' => wc_format_decimal( $item['line_total'], 2 ),
			'line_tax' => wc_format_decimal( $item['line_tax'], 2 ),
		);
	}
	$taxes = array();
	foreach ( WC()->cart->get_tax_totals() as $t ) {
		$taxes[ (string) $t->tax_rate_id ] = wc_format_decimal( $t->amount, 2 );
	}
	$totals = WC()->cart->get_totals();
	$carts[] = array(
		'id' => $i,
		'address' => array( 'country' => $addr[0], 'state' => $addr[1], 'postcode' => $addr[2] ),
		'lines' => $lines,
		'coupons_asked' => $asked,
		'coupons' => array_values( WC()->cart->get_applied_coupons() ),
		'shipping' => $chosen,
		'shipping_rates' => $rates,
		'result' => array(
			'lines' => $out_lines,
			'subtotal' => wc_format_decimal( $totals['subtotal'], 2 ),
			'subtotal_tax' => wc_format_decimal( $totals['subtotal_tax'], 2 ),
			'discount_total' => wc_format_decimal( $totals['discount_total'], 2 ),
			'discount_tax' => wc_format_decimal( $totals['discount_tax'], 2 ),
			'shipping_total' => wc_format_decimal( $totals['shipping_total'], 2 ),
			'shipping_tax' => wc_format_decimal( $totals['shipping_tax'], 2 ),
			'cart_contents_total' => wc_format_decimal( $totals['cart_contents_total'], 2 ),
			'cart_contents_tax' => wc_format_decimal( $totals['cart_contents_tax'], 2 ),
			'fee_total' => wc_format_decimal( $totals['fee_total'], 2 ),
			'total_tax' => wc_format_decimal( $totals['total_tax'], 2 ),
			'total' => wc_format_decimal( $totals['total'], 2 ),
			'taxes' => $taxes,
		),
	);
}
file_put_contents( '/out/carts.json', wp_json_encode( $carts, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES ) . "\n" );
WP_CLI::success( count( $carts ) . ' carts priced' );
