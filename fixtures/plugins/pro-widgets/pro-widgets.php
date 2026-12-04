<?php
/**
 * Plugin Name: Pro Widgets
 * Description: Premium widgets. Requires a licence key.
 * Version: 3.1.0
 * License: GPLv2
 * Update URI: https://updates.pro-widgets.example/
 */

require_once __DIR__ . '/includes/class-updater.php';

add_action( 'init', 'pro_widgets_register' );
add_action( 'admin_init', 'pro_widgets_check_licence' );

function pro_widgets_check_licence() {
	$key = get_option( 'pro_widgets_license_key' );
	$res = wp_remote_post( 'https://licensing.pro-widgets.example/api/check_license', array( 'body' => array( 'key' => $key ) ) );
	return ! is_wp_error( $res );
}

function pro_widgets_register() {
	register_post_type( 'pro_widget', array( 'public' => false ) );
}
