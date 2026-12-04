<?php
/**
 * Plugin Name: Oracle recorder
 * Description: Records what a plugin does inside the wordrust oracle (E16c-10): captures mail, blocks and logs outgoing HTTP, seeds randomness. Oracle tooling only: never shipped in core or modules.
 * License: GPL-2.0-or-later
 */

define( 'ORACLE_LOG_DIR', WP_CONTENT_DIR . '/oracle' );

function oracle_log( $file, $row ) {
	if ( ! is_dir( ORACLE_LOG_DIR ) ) {
		@mkdir( ORACLE_LOG_DIR, 0775, true );
	}
	file_put_contents( ORACLE_LOG_DIR . '/' . $file, wp_json_encode( $row ) . "\n", FILE_APPEND | LOCK_EX );
}

// Mail is captured, never delivered.
add_filter(
	'pre_wp_mail',
	function ( $short, $atts ) {
		oracle_log( 'mail.jsonl', array(
			'to'          => array_values( (array) $atts['to'] ),
			'subject'     => (string) $atts['subject'],
			'message'     => (string) $atts['message'],
			'headers'     => array_values( (array) $atts['headers'] ),
			'attachments' => array_map( 'basename', (array) $atts['attachments'] ),
		) );
		return true;
	},
	0,
	2
);

// Outgoing HTTP is refused, and each attempt recorded.
add_filter(
	'pre_http_request',
	function ( $pre, $args, $url ) {
		$p = wp_parse_url( $url );
		oracle_log( 'egress.jsonl', array(
			'method' => isset( $args['method'] ) ? $args['method'] : 'GET',
			'host'   => isset( $p['host'] ) ? $p['host'] : '',
			'path'   => isset( $p['path'] ) ? $p['path'] : '/',
		) );
		return new WP_Error( 'oracle_blocked', 'Outgoing HTTP is blocked in the oracle.' );
	},
	0,
	3
);

// The same random choices every run, as far as PHP allows.
mt_srand( 42 );
srand( 42 );
