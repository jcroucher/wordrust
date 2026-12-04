<?php
/**
 * Order history for the importer fixtures (E16d-05, M9 DoD 9.3): the same
 * orders, made through WooCommerce's own API, in whichever order storage is
 * active (generate.sh runs this once with HPOS and once with legacy posts).
 * Two registered customers and guests; simple products and variations;
 * coupons, shipping, tax; every status; a partial and a full refund.
 * Writes /out/orders-<mode>.json: what WooCommerce says each order is, for
 * the importer to match.
 */

$mode = getenv( 'ORDER_MODE' ) ?: 'hpos';
$hpos = 'yes' === get_option( 'woocommerce_custom_orders_table_enabled' );
if ( ( 'hpos' === $mode ) !== $hpos ) {
	WP_CLI::error( "storage is " . ( $hpos ? 'hpos' : 'legacy' ) . ", not $mode" );
}

WC()->frontend_includes();

function fixture_customer( $email, $first, $last ) {
	$id = wc_create_new_customer( $email, '', 'fixture-customer-password' );
	if ( is_wp_error( $id ) ) {
		WP_CLI::error( $id->get_error_message() );
	}
	$c = new WC_Customer( $id );
	$c->set_first_name( $first );
	$c->set_last_name( $last );
	foreach ( array( 'billing', 'shipping' ) as $kind ) {
		$c->{"set_{$kind}_first_name"}( $first );
		$c->{"set_{$kind}_last_name"}( $last );
		$c->{"set_{$kind}_address_1"}( '1 Harbour St' );
		$c->{"set_{$kind}_city"}( 'Brisbane' );
		$c->{"set_{$kind}_state"}( 'QLD' );
		$c->{"set_{$kind}_postcode"}( '4000' );
		$c->{"set_{$kind}_country"}( 'AU' );
	}
	$c->set_billing_email( $email );
	$c->save();
	return $id;
}

$ada = fixture_customer( 'ada@example.test', 'Ada', 'Lovelace' );
$grace = fixture_customer( 'grace@example.test', 'Grace', 'Hopper' );

$addresses = array(
	'AU' => array( 'first_name' => 'Ada', 'last_name' => 'Lovelace', 'address_1' => '1 Harbour St', 'city' => 'Brisbane', 'state' => 'QLD', 'postcode' => '4000', 'country' => 'AU', 'email' => 'ada@example.test', 'phone' => '0400000000' ),
	'US' => array( 'first_name' => 'Grace', 'last_name' => 'Hopper', 'address_1' => '2 Bay Rd', 'city' => 'Los Angeles', 'state' => 'CA', 'postcode' => '90210', 'country' => 'US', 'email' => 'grace@example.test', 'phone' => '' ),
	'NZ' => array( 'first_name' => 'Kiri', 'last_name' => 'Guest', 'address_1' => '3 Quay St', 'city' => 'Wellington', 'state' => '', 'postcode' => '6011', 'country' => 'NZ', 'email' => 'kiri@example.test', 'phone' => '' ),
);

// [customer, address, lines [sku, qty], coupons, shipping method rate id, status, date, refund]
$plan = array(
	array( $ada, 'AU', array( array( 'MUG', 2 ), array( 'TEE-M', 1 ) ), array(), 'flat_rate', 'completed', '2026-09-01 09:00:00', null ),
	array( $ada, 'AU', array( array( 'LAMP', 1 ) ), array( 'pct10' ), 'free_shipping', 'completed', '2026-09-02 10:30:00', null ),
	array( $grace, 'US', array( array( 'BOOK', 3 ), array( 'POSTER', 2 ) ), array(), 'flat_rate', 'processing', '2026-09-03 11:00:00', null ),
	array( 0, 'NZ', array( array( 'TEE-L', 2 ) ), array(), 'flat_rate', 'completed', '2026-09-04 12:15:00', null ),
	array( $grace, 'US', array( array( 'MUG', 1 ), array( 'GIFT', 1 ) ), array( 'cart5' ), 'flat_rate', 'on-hold', '2026-09-05 13:00:00', null ),
	array( $ada, 'AU', array( array( 'TEE-S', 4 ) ), array( 'line2' ), 'flat_rate', 'refunded', '2026-09-06 14:00:00', 'full' ),
	array( 0, 'AU', array( array( 'POSTER', 5 ) ), array(), 'flat_rate', 'cancelled', '2026-09-07 15:00:00', null ),
	array( $ada, 'AU', array( array( 'BOOK', 1 ), array( 'LAMP', 1 ) ), array(), 'free_shipping', 'completed', '2026-09-08 16:00:00', 'partial' ),
	array( 0, 'US', array( array( 'GIFT', 2 ) ), array(), null, 'completed', '2026-09-09 17:00:00', null ),
	array( $grace, 'US', array( array( 'TEE-M', 2 ) ), array( 'solo20' ), 'flat_rate', 'pending', '2026-09-10 18:00:00', null ),
	array( 0, 'NZ', array( array( 'MUG', 1 ) ), array(), 'flat_rate', 'failed', '2026-09-11 19:00:00', null ),
	array( $ada, 'AU', array( array( 'MUG', 3 ), array( 'BOOK', 2 ), array( 'TEE-L', 1 ) ), array( 'pct10', 'cart5' ), 'flat_rate', 'completed', '2026-09-12 20:00:00', null ),
);

/** The zone's method of $kind for $country, as WooCommerce rates it. */
function fixture_rate( $kind, $country ) {
	$package = array( 'destination' => array( 'country' => $country, 'state' => '', 'postcode' => '' ) );
	$zone = WC_Shipping_Zones::get_zone_matching_package( $package );
	foreach ( $zone->get_shipping_methods( true ) as $m ) {
		if ( $m->id === $kind ) {
			return $m;
		}
	}
	return null;
}

$out = array();
foreach ( $plan as $i => list( $customer, $where, $lines, $coupons, $ship, $status, $date, $refund ) ) {
	$order = wc_create_order( array( 'customer_id' => $customer, 'created_via' => 'checkout' ) );
	$order->set_currency( 'AUD' );
	$order->set_address( $addresses[ $where ], 'billing' );
	$order->set_address( $addresses[ $where ], 'shipping' );
	foreach ( $lines as list( $sku, $qty ) ) {
		$order->add_product( wc_get_product( wc_get_product_id_by_sku( $sku ) ), $qty );
	}
	if ( $ship ) {
		$m = fixture_rate( $ship, $addresses[ $where ]['country'] );
		$item = new WC_Order_Item_Shipping();
		$item->set_method_title( $m->get_title() );
		$item->set_method_id( $m->id );
		$item->set_instance_id( $m->get_instance_id() );
		$item->set_total( 'flat_rate' === $ship ? $m->get_option( 'cost' ) : 0 );
		$order->add_item( $item );
	}
	$order->calculate_totals();
	foreach ( $coupons as $code ) {
		$r = $order->apply_coupon( $code );
		if ( is_wp_error( $r ) ) {
			WP_CLI::error( "order $i: $code: " . $r->get_error_message() );
		}
	}
	$order->set_payment_method( 'bacs' );
	$order->set_payment_method_title( 'Direct bank transfer' );
	$order->set_transaction_id( 'fixture-' . ( $i + 1 ) );
	$order->set_customer_note( 0 === $i ? 'Leave at the door, please.' : '' );
	$order->set_date_created( $date );
	$order->save();
	$order->set_status( 'refunded' === $status ? 'completed' : $status, '', false );
	if ( in_array( $status, array( 'completed', 'processing', 'refunded' ), true ) ) {
		$order->set_date_paid( $date );
	}
	$order->save();
	if ( $refund ) {
		$amount = 'full' === $refund ? $order->get_total() : '10.00';
		$r = wc_create_refund( array( 'order_id' => $order->get_id(), 'amount' => $amount, 'reason' => 'fixture ' . $refund . ' refund', 'refund_payment' => false, 'restock_items' => false ) );
		if ( is_wp_error( $r ) ) {
			WP_CLI::error( $r->get_error_message() );
		}
		$order = wc_get_order( $order->get_id() );
	}
	$taxes = array();
	foreach ( $order->get_taxes() as $t ) {
		$taxes[ (string) $t->get_rate_id() ] = wc_format_decimal( (float) $t->get_tax_total() + (float) $t->get_shipping_tax_total(), 2 );
	}
	ksort( $taxes );
	$out[] = array(
		'id' => $order->get_id(),
		'status' => $order->get_status(),
		'currency' => $order->get_currency(),
		'email' => $order->get_billing_email(),
		'customer' => $customer ? get_userdata( $customer )->user_email : null,
		'lines' => array_values( array_map( function ( $item ) {
			$p = $item->get_product();
			return array( 'sku' => $p ? $p->get_sku() : null, 'qty' => $item->get_quantity(), 'total' => wc_format_decimal( $item->get_total(), 2 ), 'tax' => wc_format_decimal( $item->get_total_tax(), 2 ) );
		}, $order->get_items() ) ),
		'coupons' => array_values( $order->get_coupon_codes() ),
		'subtotal' => wc_format_decimal( $order->get_subtotal(), 2 ),
		'discount_total' => wc_format_decimal( $order->get_discount_total(), 2 ),
		'shipping_total' => wc_format_decimal( $order->get_shipping_total(), 2 ),
		'total_tax' => wc_format_decimal( $order->get_total_tax(), 2 ),
		'total' => wc_format_decimal( $order->get_total(), 2 ),
		'refunded' => wc_format_decimal( $order->get_total_refunded(), 2 ),
		'taxes' => $taxes,
		'created' => $order->get_date_created()->date( 'c' ),
	);
}
file_put_contents( "/out/orders-$mode.json", wp_json_encode( $out, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES ) . "\n" );
WP_CLI::success( count( $out ) . " orders ($mode)" );
