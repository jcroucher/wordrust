<?php
/**
 * The oracle's scenario runner (E16c-10): `wp eval-file runner.php
 * <scenarios.json> <out-dir>`. For each scenario it snapshots the database
 * and cron, makes the request (or runs due cron events), and writes what
 * changed to `<out-dir>/<id>.json`: the raw golden, normalised afterwards
 * by `cms-plugconv` (docs/migration/plugins.md §3.3, §3.4).
 *
 * Requests go to the web container directly (`ORACLE_SITE`), not through
 * WordPress's HTTP API, which the recorder blocks.
 *
 * Oracle tooling only. License: GPL-2.0-or-later.
 */

list( $scenarios_file, $out ) = $args;
$scenarios = json_decode( file_get_contents( $scenarios_file ), true );
if ( ! is_array( $scenarios ) ) {
	WP_CLI::error( "$scenarios_file isn't a JSON list of scenarios" );
}
if ( ! is_dir( $out ) ) {
	mkdir( $out, 0775, true );
}
$site = rtrim( getenv( 'ORACLE_SITE' ) ?: home_url(), '/' );

/** Tables compared: WordPress's and every plugin table (all with the prefix). */
function oracle_tables() {
	global $wpdb;
	$tables = array();
	foreach ( $wpdb->get_col( $wpdb->prepare( 'SHOW TABLES LIKE %s', $wpdb->esc_like( $wpdb->prefix ) . '%' ) ) as $t ) {
		$tables[ substr( $t, strlen( $wpdb->prefix ) ) ] = $t;
	}
	ksort( $tables );
	return $tables;
}

/** Rows of every table, keyed by primary key; bookkeeping left out (§3.4 DB). */
function oracle_snapshot() {
	global $wpdb;
	$snap = array();
	foreach ( oracle_tables() as $name => $table ) {
		$keys = $wpdb->get_col( "SHOW KEYS FROM `$table` WHERE Key_name = 'PRIMARY'", 4 );
		$rows = $wpdb->get_results( "SELECT * FROM `$table`", ARRAY_A );
		$out  = array();
		foreach ( $rows as $r ) {
			if ( 'options' === $name && ( 0 === strpos( $r['option_name'], '_transient' ) || 0 === strpos( $r['option_name'], '_site_transient' ) || 'cron' === $r['option_name'] ) ) {
				continue;
			}
			if ( 'postmeta' === $name && in_array( $r['meta_key'], array( '_edit_lock', '_edit_last' ), true ) ) {
				continue;
			}
			if ( 'usermeta' === $name && in_array( $r['meta_key'], array( 'session_tokens' ), true ) ) {
				continue;
			}
			unset( $r['post_modified'], $r['post_modified_gmt'] );
			$key = $keys ? implode( ':', array_map( function ( $k ) use ( $r ) { return $r[ $k ]; }, $keys ) ) : md5( wp_json_encode( $r ) );
			$out[ $key ] = $r;
		}
		$snap[ $name ] = $out;
	}
	return $snap;
}

function oracle_diff( $before, $after ) {
	$diff = array();
	foreach ( array_unique( array_merge( array_keys( $before ), array_keys( $after ) ) ) as $table ) {
		$b = isset( $before[ $table ] ) ? $before[ $table ] : array();
		$a = isset( $after[ $table ] ) ? $after[ $table ] : array();
		$d = array( 'added' => array(), 'changed' => array(), 'removed' => array() );
		foreach ( $a as $k => $row ) {
			if ( ! isset( $b[ $k ] ) ) {
				$d['added'][] = $row;
			} elseif ( $b[ $k ] != $row ) {
				$d['changed'][] = array( 'before' => array_diff_assoc( $b[ $k ], $row ), 'after' => array_diff_assoc( $row, $b[ $k ] ), 'key' => $k );
			}
		}
		foreach ( $b as $k => $row ) {
			if ( ! isset( $a[ $k ] ) ) {
				$d['removed'][] = $row;
			}
		}
		if ( $d['added'] || $d['changed'] || $d['removed'] ) {
			$diff[ $table ] = $d;
		}
	}
	return $diff;
}

/** Scheduled events as `hook` → schedules (time-free). */
function oracle_cron() {
	$out = array();
	foreach ( (array) _get_cron_array() as $events ) {
		foreach ( $events as $hook => $instances ) {
			foreach ( $instances as $e ) {
				$out[] = array( 'hook' => $hook, 'schedule' => $e['schedule'] ? $e['schedule'] : 'once', 'args' => $e['args'] );
			}
		}
	}
	usort( $out, function ( $a, $b ) { return strcmp( wp_json_encode( $a ), wp_json_encode( $b ) ); } );
	return $out;
}

/** Lines appended to a recorder log since `$from` bytes. */
function oracle_log_since( $file, $from ) {
	$path = WP_CONTENT_DIR . '/oracle/' . $file;
	if ( ! file_exists( $path ) ) {
		return array();
	}
	clearstatcache();
	$all = (string) file_get_contents( $path, false, null, $from );
	return array_values( array_map( function ( $l ) { return json_decode( $l, true ); }, array_filter( explode( "\n", $all ) ) ) );
}

function oracle_log_size( $file ) {
	$path = WP_CONTENT_DIR . '/oracle/' . $file;
	clearstatcache();
	return file_exists( $path ) ? filesize( $path ) : 0;
}

/** Cookies of a signed-in user with `role`. */
function oracle_cookies( $role ) {
	$users = get_users( array( 'role' => $role, 'number' => 1 ) );
	if ( ! $users ) {
		WP_CLI::error( "no user with the role $role" );
	}
	$id     = $users[0]->ID;
	$expire = time() + HOUR_IN_SECONDS;
	$token  = WP_Session_Tokens::get_instance( $id )->create( $expire );
	return array(
		AUTH_COOKIE      => wp_generate_auth_cookie( $id, $expire, 'auth', $token ),
		LOGGED_IN_COOKIE => wp_generate_auth_cookie( $id, $expire, 'logged_in', $token ),
	);
}

/** The outer HTML of what `select` names (`#id`, `tag`, `tag.class`, `.class`). */
function oracle_select( $html, $select ) {
	$doc = new DOMDocument();
	libxml_use_internal_errors( true );
	$doc->loadHTML( '<?xml encoding="utf-8"?>' . $html );
	libxml_clear_errors();
	$xp = new DOMXPath( $doc );
	if ( '#' === $select[0] ) {
		$q = '//*[@id="' . substr( $select, 1 ) . '"]';
	} else {
		$parts = explode( '.', $select, 2 );
		$tag   = '' === $parts[0] ? '*' : $parts[0];
		$q     = '//' . $tag . ( isset( $parts[1] ) ? '[contains(concat(" ", normalize-space(@class), " "), " ' . $parts[1] . ' ")]' : '' );
	}
	$out = array();
	foreach ( $xp->query( $q ) as $node ) {
		$out[] = $doc->saveHTML( $node );
	}
	return $out;
}

function oracle_request( $site, $s ) {
	$r       = $s['request'];
	$method  = isset( $r['method'] ) ? strtoupper( $r['method'] ) : 'GET';
	$headers = array( 'Host: ' . wp_parse_url( $site, PHP_URL_HOST ) );
	$as      = isset( $s['as'] ) ? $s['as'] : 'anonymous';
	if ( 'anonymous' !== $as ) {
		$pairs = array();
		foreach ( oracle_cookies( $as ) as $k => $v ) {
			$pairs[] = $k . '=' . rawurlencode( $v );
		}
		$headers[] = 'Cookie: ' . implode( '; ', $pairs );
	}
	$body = '';
	if ( isset( $r['form'] ) ) {
		$body      = http_build_query( $r['form'] );
		$headers[] = 'Content-Type: application/x-www-form-urlencoded';
	}
	$ctx  = stream_context_create( array( 'http' => array(
		'method'          => $method,
		'header'          => implode( "\r\n", $headers ),
		'content'         => $body,
		'ignore_errors'   => true,
		'follow_location' => 0,
		'timeout'         => 30,
	) ) );
	$res  = file_get_contents( $site . $r['path'], false, $ctx );
	$code = 0;
	$kept = array();
	foreach ( (array) $http_response_header as $h ) {
		if ( preg_match( '#^HTTP/\S+ (\d+)#', $h, $m ) ) {
			$code = (int) $m[1];
			$kept = array();
			continue;
		}
		list( $name, $value ) = array_map( 'trim', explode( ':', $h, 2 ) + array( '', '' ) );
		$lname = strtolower( $name );
		if ( in_array( $lname, array( 'content-type', 'location', 'cache-control' ), true ) ) {
			$kept[ $lname ] = $value;
		} elseif ( 'set-cookie' === $lname ) {
			$kept['set-cookie'][] = strtok( $value, '=' );
		}
	}
	$http = array( 'status' => $code, 'headers' => $kept );
	if ( isset( $s['select'] ) ) {
		$http['select'] = $s['select'];
		$http['body']   = oracle_select( (string) $res, $s['select'] );
	} else {
		$http['body'] = (string) $res;
	}
	return $http;
}

foreach ( $scenarios as $s ) {
	$id     = $s['id'];
	$record = isset( $s['record'] ) ? $s['record'] : array( 'http' );
	$mail0  = oracle_log_size( 'mail.jsonl' );
	$egr0   = oracle_log_size( 'egress.jsonl' );
	$db0    = oracle_snapshot();
	$cron0  = oracle_cron();
	// What to replay on the converted side (E16c-11).
	$golden = array( 'id' => $id, 'record' => $record, 'as' => isset( $s['as'] ) ? $s['as'] : 'anonymous' );
	foreach ( array( 'request', 'select', 'cron', 'mode' ) as $k ) {
		if ( isset( $s[ $k ] ) ) {
			$golden[ $k ] = $s[ $k ];
		}
	}
	if ( isset( $s['request'] ) ) {
		$golden['http'] = oracle_request( $site, $s );
	}
	if ( isset( $s['cron'] ) ) {
		// Every event, due or not: `advance` would have made them due.
		foreach ( (array) _get_cron_array() as $events ) {
			foreach ( $events as $hook => $instances ) {
				foreach ( $instances as $e ) {
					do_action_ref_array( $hook, $e['args'] );
				}
			}
		}
	}
	wp_cache_flush();
	$golden['db']     = (object) oracle_diff( $db0, oracle_snapshot() );
	$cron1            = oracle_cron();
	$golden['cron']   = array(
		'scheduled'   => array_values( array_udiff( $cron1, $cron0, function ( $a, $b ) { return strcmp( wp_json_encode( $a ), wp_json_encode( $b ) ); } ) ),
		'unscheduled' => array_values( array_udiff( $cron0, $cron1, function ( $a, $b ) { return strcmp( wp_json_encode( $a ), wp_json_encode( $b ) ); } ) ),
	);
	$golden['mail']   = oracle_log_since( 'mail.jsonl', $mail0 );
	$golden['egress'] = oracle_log_since( 'egress.jsonl', $egr0 );
	file_put_contents( "$out/$id.json", wp_json_encode( $golden, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE ) . "\n" );
	WP_CLI::log( "recorded $id" );
}
