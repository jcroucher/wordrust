<?php
/**
 * Plugin Name: Booking Log
 * Description: Logs bookings in its own table, with a REST route and a daily digest.
 * Version: 0.4.0
 * License: MIT
 */

register_activation_hook( __FILE__, 'booking_log_install' );

function booking_log_install() {
	global $wpdb;
	require_once ABSPATH . 'wp-admin/includes/upgrade.php';
	dbDelta( "CREATE TABLE {$wpdb->prefix}booking_log ( id bigint unsigned NOT NULL AUTO_INCREMENT, email varchar(190) NOT NULL, PRIMARY KEY (id) )" );
	wp_schedule_event( time(), 'daily', 'booking_log_digest' );
}

add_action( 'rest_api_init', function () {
	register_rest_route( 'booking-log/v1', '/entries', array(
		'methods'             => 'GET',
		'callback'            => 'booking_log_entries',
		'permission_callback' => function () { return current_user_can( 'manage_options' ); },
	) );
} );

add_action( 'booking_log_digest', 'booking_log_send_digest' );
do_action( 'booking_log_digest' );

function booking_log_send_digest() {
	wp_mail( get_option( 'admin_email' ), 'Bookings today', 'See the log.' );
}

// Two things that can't map: raw SQL and a read-time option override.
add_filter( 'posts_where', 'booking_log_where' );
add_filter( 'pre_option_blogname', 'booking_log_name' );
