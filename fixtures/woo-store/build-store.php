<?php
/**
 * The M9 fixture store (E16d), built through WooCommerce's own APIs: tax
 * rates (priorities, a compound rate, a reduced class), shipping zones
 * (flat, free over an amount, free with a coupon, the rest of the world),
 * coupons of every kind, and simple and variable products. Writes
 * /out/store.json: the configuration, for the converted side's pricing.
 */

update_option( 'woocommerce_default_country', 'AU:QLD' );
update_option( 'woocommerce_currency', 'AUD' );
update_option( 'woocommerce_price_num_decimals', 2 );
update_option( 'woocommerce_calc_taxes', 'yes' );
update_option( 'woocommerce_prices_include_tax', 'no' );
update_option( 'woocommerce_tax_round_at_subtotal', 'no' );
update_option( 'woocommerce_tax_display_cart', 'excl' );
update_option( 'woocommerce_tax_based_on', 'shipping' );
update_option( 'woocommerce_shipping_tax_class', 'inherit' );
update_option( 'woocommerce_enable_coupons', 'yes' );
update_option( 'woocommerce_calc_discounts_sequentially', 'no' );
update_option( 'woocommerce_ship_to_countries', '' );
update_option( 'woocommerce_specific_allowed_countries', array() );
WC_Tax::create_tax_class( 'Reduced rate', 'reduced-rate' );

$rates = array(
	array( 'AU', '', '10.0000', 'GST', 1, 0, 1, '' ),
	array( 'AU', '', '5.0000', 'GST reduced', 1, 0, 1, 'reduced-rate' ),
	array( 'US', 'CA', '7.2500', 'CA sales tax', 1, 0, 1, '' ),
	array( 'US', 'CA', '1.0000', 'CA district', 2, 1, 0, '' ),
	array( 'US', 'CA', '3.5000', 'CA reduced', 1, 0, 0, 'reduced-rate' ),
);
foreach ( $rates as $r ) {
	WC_Tax::_insert_tax_rate( array(
		'tax_rate_country' => $r[0], 'tax_rate_state' => $r[1], 'tax_rate' => $r[2], 'tax_rate_name' => $r[3],
		'tax_rate_priority' => $r[4], 'tax_rate_compound' => $r[5], 'tax_rate_shipping' => $r[6], 'tax_rate_order' => 0, 'tax_rate_class' => $r[7],
	) );
}

function fixture_zone( $name, $order, $locations, $methods ) {
	$zone = new WC_Shipping_Zone();
	$zone->set_zone_name( $name );
	$zone->set_zone_order( $order );
	foreach ( $locations as $l ) {
		$zone->add_location( $l[0], $l[1] );
	}
	$zone->save();
	foreach ( $methods as $m ) {
		$id = $zone->add_shipping_method( $m[0] );
		update_option( "woocommerce_{$m[0]}_{$id}_settings", $m[1] );
	}
	return $zone;
}
fixture_zone( 'Australia', 1, array( array( 'AU', 'country' ) ), array(
	array( 'flat_rate', array( 'title' => 'Flat rate', 'tax_status' => 'taxable', 'cost' => '10.00' ) ),
	array( 'free_shipping', array( 'title' => 'Free shipping', 'requires' => 'min_amount', 'min_amount' => '100.00', 'ignore_discounts' => 'no' ) ),
) );
fixture_zone( 'United States', 2, array( array( 'US', 'country' ) ), array(
	array( 'flat_rate', array( 'title' => 'Flat rate', 'tax_status' => 'taxable', 'cost' => '15.00' ) ),
	array( 'free_shipping', array( 'title' => 'Free shipping', 'requires' => 'coupon' ) ),
) );
$rest = new WC_Shipping_Zone( 0 );
$id = $rest->add_shipping_method( 'flat_rate' );
update_option( "woocommerce_flat_rate_{$id}_settings", array( 'title' => 'International', 'tax_status' => 'none', 'cost' => '25.00' ) );

$size = wc_create_attribute( array( 'name' => 'Size', 'slug' => 'size', 'type' => 'select' ) );
register_taxonomy( 'pa_size', array( 'product' ) );
foreach ( array( 'S', 'M', 'L' ) as $t ) {
	wp_insert_term( $t, 'pa_size', array( 'slug' => strtolower( $t ) ) );
}

function fixture_simple( $name, $sku, $price, $extra = array() ) {
	$p = new WC_Product_Simple();
	$p->set_name( $name );
	$p->set_sku( $sku );
	$p->set_regular_price( $price );
	foreach ( $extra as $k => $v ) {
		$p->{"set_$k"}( $v );
	}
	$p->save();
	return $p;
}
fixture_simple( 'Harbour mug', 'MUG', '19.95' );
fixture_simple( 'Field guide', 'BOOK', '12.99', array( 'tax_class' => 'reduced-rate' ) );
fixture_simple( 'Poster', 'POSTER', '7.33' );
fixture_simple( 'Desk lamp', 'LAMP', '149.00' );
fixture_simple( 'Gift card', 'GIFT', '50.00', array( 'virtual' => true, 'tax_status' => 'none' ) );

$tee = new WC_Product_Variable();
$tee->set_name( 'Harbour tee' );
$tee->set_sku( 'TEE' );
$attr = new WC_Product_Attribute();
$attr->set_id( $size );
$attr->set_name( 'pa_size' );
$attr->set_options( array( 's', 'm', 'l' ) );
$attr->set_visible( true );
$attr->set_variation( true );
$tee->set_attributes( array( $attr ) );
$tee->save();
foreach ( array( array( 's', 'TEE-S', '25.00', '' ), array( 'm', 'TEE-M', '25.00', '22.00' ), array( 'l', 'TEE-L', '27.50', '' ) ) as $v ) {
	$var = new WC_Product_Variation();
	$var->set_parent_id( $tee->get_id() );
	$var->set_attributes( array( 'pa_size' => $v[0] ) );
	$var->set_sku( $v[1] );
	$var->set_regular_price( $v[2] );
	if ( $v[3] ) {
		$var->set_sale_price( $v[3] );
	}
	$var->save();
}
WC_Product_Variable::sync( $tee->get_id() );

function fixture_coupon( $code, $type, $amount, $extra = array() ) {
	$c = new WC_Coupon();
	$c->set_code( $code );
	$c->set_discount_type( $type );
	$c->set_amount( $amount );
	foreach ( $extra as $k => $v ) {
		$c->{"set_$k"}( $v );
	}
	$c->save();
}
fixture_coupon( 'pct10', 'percent', '10' );
fixture_coupon( 'cart5', 'fixed_cart', '5' );
fixture_coupon( 'line2', 'fixed_product', '2' );
fixture_coupon( 'freeship', 'percent', '0', array( 'free_shipping' => true ) );
fixture_coupon( 'pct15nosale', 'percent', '15', array( 'exclude_sale_items' => true ) );
fixture_coupon( 'solo20', 'percent', '20', array( 'individual_use' => true ) );

// The configuration, as the converted side reads it.
$store = array(
	'currency' => get_woocommerce_currency(),
	'decimals' => wc_get_price_decimals(),
	'prices_include_tax' => wc_prices_include_tax(),
	'round_at_subtotal' => 'yes' === get_option( 'woocommerce_tax_round_at_subtotal' ),
	'tax_rates' => array(),
	'zones' => array(),
	'products' => array(),
	'coupons' => array(),
);
global $wpdb;
foreach ( $wpdb->get_results( "SELECT * FROM {$wpdb->prefix}woocommerce_tax_rates ORDER BY tax_rate_order, tax_rate_id", ARRAY_A ) as $r ) {
	$store['tax_rates'][] = array(
		'id' => (int) $r['tax_rate_id'], 'country' => $r['tax_rate_country'], 'state' => $r['tax_rate_state'],
		'rate' => $r['tax_rate'], 'name' => $r['tax_rate_name'], 'priority' => (int) $r['tax_rate_priority'],
		'compound' => (bool) $r['tax_rate_compound'], 'shipping' => (bool) $r['tax_rate_shipping'], 'class' => $r['tax_rate_class'],
	);
}
foreach ( array_merge( WC_Shipping_Zones::get_zones(), array( array( 'zone_id' => 0 ) ) ) as $z ) {
	$zone = new WC_Shipping_Zone( $z['zone_id'] );
	$methods = array();
	foreach ( $zone->get_shipping_methods() as $m ) {
		$methods[] = array( 'id' => $m->get_rate_id(), 'kind' => $m->id, 'title' => $m->get_title(), 'settings' => $m->instance_settings );
	}
	$store['zones'][] = array(
		'id' => $zone->get_id(), 'name' => $zone->get_zone_name(), 'order' => $zone->get_zone_order(),
		'locations' => array_map( function ( $l ) { return array( 'code' => $l->code, 'type' => $l->type ); }, $zone->get_zone_locations() ),
		'methods' => $methods,
	);
}
foreach ( wc_get_products( array( 'limit' => -1, 'type' => array( 'simple', 'variation' ) ) ) as $p ) {
	$store['products'][] = array(
		'sku' => $p->get_sku(), 'name' => $p->get_name(), 'regular_price' => $p->get_regular_price(), 'sale_price' => $p->get_sale_price(),
		'tax_class' => $p->get_tax_class(), 'tax_status' => $p->get_tax_status(), 'virtual' => $p->is_virtual(),
	);
}
foreach ( get_posts( array( 'post_type' => 'shop_coupon', 'numberposts' => -1 ) ) as $post ) {
	$c = new WC_Coupon( $post->ID );
	$store['coupons'][] = array(
		'code' => $c->get_code(), 'type' => $c->get_discount_type(), 'amount' => $c->get_amount(),
		'free_shipping' => $c->get_free_shipping(), 'exclude_sale_items' => $c->get_exclude_sale_items(), 'individual_use' => $c->get_individual_use(),
	);
}
// Stable order, whatever the creation times.
usort( $store['products'], function ( $a, $b ) { return strcmp( $a['sku'], $b['sku'] ); } );
usort( $store['coupons'], function ( $a, $b ) { return strcmp( $a['code'], $b['code'] ); } );
file_put_contents( '/out/store.json', wp_json_encode( $store, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES ) . "\n" );
WP_CLI::success( 'store built' );
