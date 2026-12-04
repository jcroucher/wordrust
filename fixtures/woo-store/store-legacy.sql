-- MySQL dump 10.13  Distrib 8.4.11, for Linux (aarch64)
--
-- Host: localhost    Database: wordpress
-- ------------------------------------------------------
-- Server version	8.4.11

/*!40101 SET @OLD_CHARACTER_SET_CLIENT=@@CHARACTER_SET_CLIENT */;
/*!40101 SET @OLD_CHARACTER_SET_RESULTS=@@CHARACTER_SET_RESULTS */;
/*!40101 SET @OLD_COLLATION_CONNECTION=@@COLLATION_CONNECTION */;
/*!50503 SET NAMES utf8mb4 */;
/*!40103 SET @OLD_TIME_ZONE=@@TIME_ZONE */;
/*!40103 SET TIME_ZONE='+00:00' */;
/*!40014 SET @OLD_UNIQUE_CHECKS=@@UNIQUE_CHECKS, UNIQUE_CHECKS=0 */;
/*!40014 SET @OLD_FOREIGN_KEY_CHECKS=@@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS=0 */;
/*!40101 SET @OLD_SQL_MODE=@@SQL_MODE, SQL_MODE='NO_AUTO_VALUE_ON_ZERO' */;
/*!40111 SET @OLD_SQL_NOTES=@@SQL_NOTES, SQL_NOTES=0 */;

--
-- Table structure for table `wp_commentmeta`
--

DROP TABLE IF EXISTS `wp_commentmeta`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_commentmeta` (
  `meta_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `comment_id` bigint unsigned NOT NULL DEFAULT '0',
  `meta_key` varchar(255) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `meta_value` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci,
  PRIMARY KEY (`meta_id`),
  KEY `comment_id` (`comment_id`),
  KEY `meta_key` (`meta_key`(191))
) ENGINE=InnoDB AUTO_INCREMENT=36 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_commentmeta`
--

LOCK TABLES `wp_commentmeta` WRITE;
/*!40000 ALTER TABLE `wp_commentmeta` DISABLE KEYS */;
INSERT INTO `wp_commentmeta` VALUES (1,2,'note_group','email_notification'),(2,3,'note_group','order_update'),(3,4,'note_group','email_notification'),(4,5,'note_group','email_notification'),(5,6,'note_group','order_update'),(6,7,'note_group','email_notification'),(7,8,'note_group','order_update'),(8,9,'note_group','email_notification'),(9,10,'note_group','email_notification'),(10,11,'note_group','email_notification'),(11,12,'note_group','order_update'),(12,13,'note_group','email_notification'),(13,14,'note_group','order_update'),(14,15,'note_group','email_notification'),(15,16,'note_group','email_notification'),(16,17,'note_group','email_notification'),(17,18,'note_group','order_update'),(18,19,'note_group','email_notification'),(19,20,'note_group','email_notification'),(20,21,'note_group','order_update'),(21,22,'note_group','order_update'),(22,23,'note_group','email_notification'),(23,24,'note_group','email_notification'),(24,25,'note_group','order_update'),(25,26,'note_group','email_notification'),(26,27,'note_group','email_notification'),(27,28,'note_group','email_notification'),(28,29,'note_group','order_update'),(29,30,'note_group','email_notification'),(30,31,'note_group','email_notification'),(31,32,'note_group','order_update'),(32,33,'note_group','email_notification'),(33,34,'note_group','email_notification'),(34,35,'note_group','order_update'),(35,36,'note_group','email_notification');
/*!40000 ALTER TABLE `wp_commentmeta` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_comments`
--

DROP TABLE IF EXISTS `wp_comments`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_comments` (
  `comment_ID` bigint unsigned NOT NULL AUTO_INCREMENT,
  `comment_post_ID` bigint unsigned NOT NULL DEFAULT '0',
  `comment_author` tinytext CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `comment_author_email` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `comment_author_url` varchar(200) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `comment_author_IP` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `comment_date` datetime NOT NULL DEFAULT '0000-00-00 00:00:00',
  `comment_date_gmt` datetime NOT NULL DEFAULT '0000-00-00 00:00:00',
  `comment_content` text CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `comment_karma` int NOT NULL DEFAULT '0',
  `comment_approved` varchar(20) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '1',
  `comment_agent` varchar(255) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `comment_type` varchar(20) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT 'comment',
  `comment_parent` bigint unsigned NOT NULL DEFAULT '0',
  `user_id` bigint unsigned NOT NULL DEFAULT '0',
  PRIMARY KEY (`comment_ID`),
  KEY `comment_post_ID` (`comment_post_ID`),
  KEY `comment_approved_date_gmt` (`comment_approved`,`comment_date_gmt`),
  KEY `comment_date_gmt` (`comment_date_gmt`),
  KEY `comment_parent` (`comment_parent`),
  KEY `comment_author_email` (`comment_author_email`(10)),
  KEY `woo_idx_comment_type` (`comment_type`),
  KEY `woo_idx_comment_date_type` (`comment_date_gmt`,`comment_type`,`comment_approved`,`comment_post_ID`),
  KEY `woo_idx_comment_approved_type` (`comment_approved`,`comment_type`,`comment_post_ID`)
) ENGINE=InnoDB AUTO_INCREMENT=37 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_comments`
--

LOCK TABLES `wp_comments` WRITE;
/*!40000 ALTER TABLE `wp_comments` DISABLE KEYS */;
INSERT INTO `wp_comments` VALUES (1,1,'A WordPress Commenter','wapuu@wordpress.example','https://wordpress.org/','','2026-10-26 22:17:31','2026-10-26 22:17:31','Hi, this is a comment.\nTo get started with moderating, editing, and deleting comments, please visit the Comments screen in the dashboard.\nCommenter avatars come from <a href=\"https://gravatar.com/\">Gravatar</a>.',0,'1','','comment',0,0),(2,25,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:26','2026-10-26 22:18:26','Email \"Completed order\" failed to send: Could not instantiate mail function..',0,'1','WooCommerce','order_note',0,0),(3,25,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:26','2026-10-26 22:18:26','Order status changed from Pending payment to Completed.',0,'1','WooCommerce','order_note',0,0),(4,25,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:26','2026-10-26 22:18:26','Email \"New order\" failed to send: Could not instantiate mail function..',0,'1','WooCommerce','order_note',0,0),(5,26,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:27','2026-10-26 22:18:27','Email \"Completed order\" failed to send: Could not instantiate mail function..',0,'1','WooCommerce','order_note',0,0),(6,26,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:27','2026-10-26 22:18:27','Order status changed from Pending payment to Completed.',0,'1','WooCommerce','order_note',0,0),(7,26,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:27','2026-10-26 22:18:27','Email \"New order\" failed to send: Could not instantiate mail function..',0,'1','WooCommerce','order_note',0,0),(8,27,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:27','2026-10-26 22:18:27','Order status changed from Pending payment to Processing.',0,'1','WooCommerce','order_note',0,0),(9,27,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:27','2026-10-26 22:18:27','Email \"New order\" failed to send: Could not instantiate mail function..',0,'1','WooCommerce','order_note',0,0),(10,27,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:27','2026-10-26 22:18:27','Email \"Processing order\" failed to send: Could not instantiate mail function..',0,'1','WooCommerce','order_note',0,0),(11,28,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:28','2026-10-26 22:18:28','Email \"Completed order\" failed to send: Could not instantiate mail function..',0,'1','WooCommerce','order_note',0,0),(12,28,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:28','2026-10-26 22:18:28','Order status changed from Pending payment to Completed.',0,'1','WooCommerce','order_note',0,0),(13,28,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:28','2026-10-26 22:18:28','Email \"New order\" failed to send: Could not instantiate mail function..',0,'1','WooCommerce','order_note',0,0),(14,29,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:29','2026-10-26 22:18:29','Order status changed from Pending payment to On hold.',0,'1','WooCommerce','order_note',0,0),(15,29,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:29','2026-10-26 22:18:29','Email \"New order\" failed to send: Could not instantiate mail function..',0,'1','WooCommerce','order_note',0,0),(16,29,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:29','2026-10-26 22:18:29','Email \"Order on-hold\" failed to send: Could not instantiate mail function..',0,'1','WooCommerce','order_note',0,0),(17,30,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:29','2026-10-26 22:18:29','Email \"Completed order\" failed to send: Could not instantiate mail function..',0,'1','WooCommerce','order_note',0,0),(18,30,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:29','2026-10-26 22:18:29','Order status changed from Pending payment to Completed.',0,'1','WooCommerce','order_note',0,0),(19,30,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:29','2026-10-26 22:18:29','Email \"New order\" failed to send: Could not instantiate mail function..',0,'1','WooCommerce','order_note',0,0),(20,30,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:29','2026-10-26 22:18:29','Email \"Refunded order\" failed to send: Could not instantiate mail function..',0,'1','WooCommerce','order_note',0,0),(21,30,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:29','2026-10-26 22:18:29','Order status changed from Completed to Refunded.',0,'1','WooCommerce','order_note',0,0),(22,32,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:30','2026-10-26 22:18:30','Order status changed from Pending payment to Cancelled.',0,'1','WooCommerce','order_note',0,0),(23,32,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:30','2026-10-26 22:18:30','Email \"Cancelled order\" failed to send: Could not instantiate mail function..',0,'1','WooCommerce','order_note',0,0),(24,33,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:30','2026-10-26 22:18:30','Email \"Completed order\" failed to send: Could not instantiate mail function..',0,'1','WooCommerce','order_note',0,0),(25,33,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:30','2026-10-26 22:18:30','Order status changed from Pending payment to Completed.',0,'1','WooCommerce','order_note',0,0),(26,33,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:30','2026-10-26 22:18:30','Email \"New order\" failed to send: Could not instantiate mail function..',0,'1','WooCommerce','order_note',0,0),(27,33,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:30','2026-10-26 22:18:30','Email \"Refunded order\" failed to send: Could not instantiate mail function..',0,'1','WooCommerce','order_note',0,0),(28,35,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:31','2026-10-26 22:18:31','Email \"Completed order\" failed to send: Could not instantiate mail function..',0,'1','WooCommerce','order_note',0,0),(29,35,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:31','2026-10-26 22:18:31','Order status changed from Pending payment to Completed.',0,'1','WooCommerce','order_note',0,0),(30,35,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:31','2026-10-26 22:18:31','Email \"New order\" failed to send: Could not instantiate mail function..',0,'1','WooCommerce','order_note',0,0),(31,37,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:32','2026-10-26 22:18:32','Email \"Failed order\" failed to send: Could not instantiate mail function..',0,'1','WooCommerce','order_note',0,0),(32,37,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:32','2026-10-26 22:18:32','Order status changed from Pending payment to Failed.',0,'1','WooCommerce','order_note',0,0),(33,37,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:32','2026-10-26 22:18:32','Email \"Failed order\" failed to send: Could not instantiate mail function..',0,'1','WooCommerce','order_note',0,0),(34,38,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:33','2026-10-26 22:18:33','Email \"Completed order\" failed to send: Could not instantiate mail function..',0,'1','WooCommerce','order_note',0,0),(35,38,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:33','2026-10-26 22:18:33','Order status changed from Pending payment to Completed.',0,'1','WooCommerce','order_note',0,0),(36,38,'WooCommerce','woocommerce@noreply.com','','','2026-10-26 22:18:33','2026-10-26 22:18:33','Email \"New order\" failed to send: Could not instantiate mail function..',0,'1','WooCommerce','order_note',0,0);
/*!40000 ALTER TABLE `wp_comments` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_links`
--

DROP TABLE IF EXISTS `wp_links`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_links` (
  `link_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `link_url` varchar(255) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `link_name` varchar(255) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `link_image` varchar(255) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `link_target` varchar(25) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `link_description` varchar(255) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `link_visible` varchar(20) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT 'Y',
  `link_owner` bigint unsigned NOT NULL DEFAULT '1',
  `link_rating` int NOT NULL DEFAULT '0',
  `link_updated` datetime NOT NULL DEFAULT '0000-00-00 00:00:00',
  `link_rel` varchar(255) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `link_notes` mediumtext CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `link_rss` varchar(255) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  PRIMARY KEY (`link_id`),
  KEY `link_visible` (`link_visible`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_links`
--

LOCK TABLES `wp_links` WRITE;
/*!40000 ALTER TABLE `wp_links` DISABLE KEYS */;
/*!40000 ALTER TABLE `wp_links` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_options`
--

DROP TABLE IF EXISTS `wp_options`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_options` (
  `option_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `option_name` varchar(191) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `option_value` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `autoload` varchar(20) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT 'yes',
  PRIMARY KEY (`option_id`),
  UNIQUE KEY `option_name` (`option_name`),
  KEY `autoload` (`autoload`)
) ENGINE=InnoDB AUTO_INCREMENT=391 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_options`
--

LOCK TABLES `wp_options` WRITE;
/*!40000 ALTER TABLE `wp_options` DISABLE KEYS */;
INSERT INTO `wp_options` VALUES (1,'cron','a:10:{i:1793053066;a:3:{s:32:\"recovery_mode_clean_expired_keys\";a:1:{s:32:\"40cd750bba9870f18aada2478b24840a\";a:3:{s:8:\"schedule\";s:5:\"daily\";s:4:\"args\";a:0:{}s:8:\"interval\";i:86400;}}s:34:\"wp_privacy_delete_old_export_files\";a:1:{s:32:\"40cd750bba9870f18aada2478b24840a\";a:3:{s:8:\"schedule\";s:6:\"hourly\";s:4:\"args\";a:0:{}s:8:\"interval\";i:3600;}}s:41:\"wp_privacy_personal_data_cleanup_requests\";a:1:{s:32:\"40cd750bba9870f18aada2478b24840a\";a:3:{s:8:\"schedule\";s:5:\"daily\";s:4:\"args\";a:0:{}s:8:\"interval\";i:86400;}}}i:1793053068;a:1:{s:30:\"wp_delete_temp_updater_backups\";a:1:{s:32:\"40cd750bba9870f18aada2478b24840a\";a:3:{s:8:\"schedule\";s:6:\"weekly\";s:4:\"args\";a:0:{}s:8:\"interval\";i:604800;}}}i:1793053069;a:1:{s:26:\"action_scheduler_run_queue\";a:1:{s:32:\"0d04ed39571b55704c122d726248bbac\";a:3:{s:8:\"schedule\";s:12:\"every_minute\";s:4:\"args\";a:1:{i:0;s:7:\"WP Cron\";}s:8:\"interval\";i:60;}}}i:1793053073;a:3:{s:20:\"jetpack_clean_nonces\";a:1:{s:32:\"40cd750bba9870f18aada2478b24840a\";a:3:{s:8:\"schedule\";s:6:\"hourly\";s:4:\"args\";a:0:{}s:8:\"interval\";i:3600;}}s:20:\"jetpack_v2_heartbeat\";a:1:{s:32:\"40cd750bba9870f18aada2478b24840a\";a:3:{s:8:\"schedule\";s:5:\"daily\";s:4:\"args\";a:0:{}s:8:\"interval\";i:86400;}}s:33:\"wc_admin_process_orders_milestone\";a:1:{s:32:\"40cd750bba9870f18aada2478b24840a\";a:3:{s:8:\"schedule\";s:6:\"hourly\";s:4:\"args\";a:0:{}s:8:\"interval\";i:3600;}}}i:1793053074;a:1:{s:31:\"woocommerce_flush_rewrite_rules\";a:1:{s:32:\"40cd750bba9870f18aada2478b24840a\";a:2:{s:8:\"schedule\";b:0;s:4:\"args\";a:0:{}}}}i:1793056651;a:1:{s:16:\"wp_version_check\";a:1:{s:32:\"40cd750bba9870f18aada2478b24840a\";a:3:{s:8:\"schedule\";s:10:\"twicedaily\";s:4:\"args\";a:0:{}s:8:\"interval\";i:43200;}}}i:1793058451;a:1:{s:17:\"wp_update_plugins\";a:1:{s:32:\"40cd750bba9870f18aada2478b24840a\";a:3:{s:8:\"schedule\";s:10:\"twicedaily\";s:4:\"args\";a:0:{}s:8:\"interval\";i:43200;}}}i:1793060251;a:1:{s:16:\"wp_update_themes\";a:1:{s:32:\"40cd750bba9870f18aada2478b24840a\";a:3:{s:8:\"schedule\";s:10:\"twicedaily\";s:4:\"args\";a:0:{}s:8:\"interval\";i:43200;}}}i:1793139466;a:1:{s:30:\"wp_site_health_scheduled_check\";a:1:{s:32:\"40cd750bba9870f18aada2478b24840a\";a:3:{s:8:\"schedule\";s:6:\"weekly\";s:4:\"args\";a:0:{}s:8:\"interval\";i:604800;}}}s:7:\"version\";i:2;}','on'),(2,'siteurl','https://store.example.test','on'),(3,'home','https://store.example.test','on'),(4,'blogname','Fixture Store','on'),(5,'blogdescription','','on'),(6,'users_can_register','0','on'),(7,'admin_email','admin@example.test','on'),(8,'start_of_week','1','on'),(9,'use_balanceTags','0','on'),(10,'use_smilies','1','on'),(11,'require_name_email','1','on'),(12,'comments_notify','1','on'),(13,'posts_per_rss','10','on'),(14,'rss_use_excerpt','0','on'),(15,'mailserver_url','mail.example.com','on'),(16,'mailserver_login','login@example.com','on'),(17,'mailserver_pass','','on'),(18,'mailserver_port','110','on'),(19,'default_category','1','on'),(20,'default_comment_status','open','on'),(21,'default_ping_status','open','on'),(22,'default_pingback_flag','1','on'),(23,'posts_per_page','10','on'),(24,'date_format','F j, Y','on'),(25,'time_format','g:i a','on'),(26,'links_updated_date_format','F j, Y g:i a','on'),(27,'comment_moderation','0','on'),(28,'moderation_notify','1','on'),(29,'permalink_structure','/%postname%/','on'),(30,'rewrite_rules','a:187:{s:24:\"^wc-auth/v([1]{1})/(.*)?\";s:63:\"index.php?wc-auth-version=$matches[1]&wc-auth-route=$matches[2]\";s:21:\"^wc/file/transient/?$\";s:33:\"index.php?wc-transient-file-name=\";s:24:\"^wc/file/transient/(.+)$\";s:44:\"index.php?wc-transient-file-name=$matches[1]\";s:22:\"^wc-api/v([1-3]{1})/?$\";s:51:\"index.php?wc-api-version=$matches[1]&wc-api-route=/\";s:24:\"^wc-api/v([1-3]{1})(.*)?\";s:61:\"index.php?wc-api-version=$matches[1]&wc-api-route=$matches[2]\";s:7:\"shop/?$\";s:27:\"index.php?post_type=product\";s:37:\"shop/feed/(feed|rdf|rss|rss2|atom)/?$\";s:44:\"index.php?post_type=product&feed=$matches[1]\";s:32:\"shop/(feed|rdf|rss|rss2|atom)/?$\";s:44:\"index.php?post_type=product&feed=$matches[1]\";s:24:\"shop/page/([0-9]{1,})/?$\";s:45:\"index.php?post_type=product&paged=$matches[1]\";s:11:\"^wp-json/?$\";s:22:\"index.php?rest_route=/\";s:14:\"^wp-json/(.*)?\";s:33:\"index.php?rest_route=/$matches[1]\";s:21:\"^index.php/wp-json/?$\";s:22:\"index.php?rest_route=/\";s:24:\"^index.php/wp-json/(.*)?\";s:33:\"index.php?rest_route=/$matches[1]\";s:17:\"^wp-sitemap\\.xml$\";s:23:\"index.php?sitemap=index\";s:17:\"^wp-sitemap\\.xsl$\";s:36:\"index.php?sitemap-stylesheet=sitemap\";s:23:\"^wp-sitemap-index\\.xsl$\";s:34:\"index.php?sitemap-stylesheet=index\";s:48:\"^wp-sitemap-([a-z]+?)-([a-z\\d_-]+?)-(\\d+?)\\.xml$\";s:75:\"index.php?sitemap=$matches[1]&sitemap-subtype=$matches[2]&paged=$matches[3]\";s:34:\"^wp-sitemap-([a-z]+?)-(\\d+?)\\.xml$\";s:47:\"index.php?sitemap=$matches[1]&paged=$matches[2]\";s:15:\"^checkout-link$\";s:28:\"index.php?checkout-link=true\";s:47:\"category/(.+?)/feed/(feed|rdf|rss|rss2|atom)/?$\";s:52:\"index.php?category_name=$matches[1]&feed=$matches[2]\";s:42:\"category/(.+?)/(feed|rdf|rss|rss2|atom)/?$\";s:52:\"index.php?category_name=$matches[1]&feed=$matches[2]\";s:23:\"category/(.+?)/embed/?$\";s:46:\"index.php?category_name=$matches[1]&embed=true\";s:35:\"category/(.+?)/page/?([0-9]{1,})/?$\";s:53:\"index.php?category_name=$matches[1]&paged=$matches[2]\";s:43:\"category/(.+?)/wc/file/transient(/(.*))?/?$\";s:65:\"index.php?category_name=$matches[1]&wc/file/transient=$matches[3]\";s:32:\"category/(.+?)/wc-api(/(.*))?/?$\";s:54:\"index.php?category_name=$matches[1]&wc-api=$matches[3]\";s:17:\"category/(.+?)/?$\";s:35:\"index.php?category_name=$matches[1]\";s:44:\"tag/([^/]+)/feed/(feed|rdf|rss|rss2|atom)/?$\";s:42:\"index.php?tag=$matches[1]&feed=$matches[2]\";s:39:\"tag/([^/]+)/(feed|rdf|rss|rss2|atom)/?$\";s:42:\"index.php?tag=$matches[1]&feed=$matches[2]\";s:20:\"tag/([^/]+)/embed/?$\";s:36:\"index.php?tag=$matches[1]&embed=true\";s:32:\"tag/([^/]+)/page/?([0-9]{1,})/?$\";s:43:\"index.php?tag=$matches[1]&paged=$matches[2]\";s:40:\"tag/([^/]+)/wc/file/transient(/(.*))?/?$\";s:55:\"index.php?tag=$matches[1]&wc/file/transient=$matches[3]\";s:29:\"tag/([^/]+)/wc-api(/(.*))?/?$\";s:44:\"index.php?tag=$matches[1]&wc-api=$matches[3]\";s:14:\"tag/([^/]+)/?$\";s:25:\"index.php?tag=$matches[1]\";s:45:\"type/([^/]+)/feed/(feed|rdf|rss|rss2|atom)/?$\";s:50:\"index.php?post_format=$matches[1]&feed=$matches[2]\";s:40:\"type/([^/]+)/(feed|rdf|rss|rss2|atom)/?$\";s:50:\"index.php?post_format=$matches[1]&feed=$matches[2]\";s:21:\"type/([^/]+)/embed/?$\";s:44:\"index.php?post_format=$matches[1]&embed=true\";s:33:\"type/([^/]+)/page/?([0-9]{1,})/?$\";s:51:\"index.php?post_format=$matches[1]&paged=$matches[2]\";s:15:\"type/([^/]+)/?$\";s:33:\"index.php?post_format=$matches[1]\";s:44:\"brand/(.+?)/feed/(feed|rdf|rss|rss2|atom)/?$\";s:52:\"index.php?product_brand=$matches[1]&feed=$matches[2]\";s:39:\"brand/(.+?)/(feed|rdf|rss|rss2|atom)/?$\";s:52:\"index.php?product_brand=$matches[1]&feed=$matches[2]\";s:20:\"brand/(.+?)/embed/?$\";s:46:\"index.php?product_brand=$matches[1]&embed=true\";s:32:\"brand/(.+?)/page/?([0-9]{1,})/?$\";s:53:\"index.php?product_brand=$matches[1]&paged=$matches[2]\";s:14:\"brand/(.+?)/?$\";s:35:\"index.php?product_brand=$matches[1]\";s:55:\"product-category/(.+?)/feed/(feed|rdf|rss|rss2|atom)/?$\";s:50:\"index.php?product_cat=$matches[1]&feed=$matches[2]\";s:50:\"product-category/(.+?)/(feed|rdf|rss|rss2|atom)/?$\";s:50:\"index.php?product_cat=$matches[1]&feed=$matches[2]\";s:31:\"product-category/(.+?)/embed/?$\";s:44:\"index.php?product_cat=$matches[1]&embed=true\";s:43:\"product-category/(.+?)/page/?([0-9]{1,})/?$\";s:51:\"index.php?product_cat=$matches[1]&paged=$matches[2]\";s:25:\"product-category/(.+?)/?$\";s:33:\"index.php?product_cat=$matches[1]\";s:52:\"product-tag/([^/]+)/feed/(feed|rdf|rss|rss2|atom)/?$\";s:50:\"index.php?product_tag=$matches[1]&feed=$matches[2]\";s:47:\"product-tag/([^/]+)/(feed|rdf|rss|rss2|atom)/?$\";s:50:\"index.php?product_tag=$matches[1]&feed=$matches[2]\";s:28:\"product-tag/([^/]+)/embed/?$\";s:44:\"index.php?product_tag=$matches[1]&embed=true\";s:40:\"product-tag/([^/]+)/page/?([0-9]{1,})/?$\";s:51:\"index.php?product_tag=$matches[1]&paged=$matches[2]\";s:22:\"product-tag/([^/]+)/?$\";s:33:\"index.php?product_tag=$matches[1]\";s:35:\"product/[^/]+/attachment/([^/]+)/?$\";s:32:\"index.php?attachment=$matches[1]\";s:45:\"product/[^/]+/attachment/([^/]+)/trackback/?$\";s:37:\"index.php?attachment=$matches[1]&tb=1\";s:65:\"product/[^/]+/attachment/([^/]+)/feed/(feed|rdf|rss|rss2|atom)/?$\";s:49:\"index.php?attachment=$matches[1]&feed=$matches[2]\";s:60:\"product/[^/]+/attachment/([^/]+)/(feed|rdf|rss|rss2|atom)/?$\";s:49:\"index.php?attachment=$matches[1]&feed=$matches[2]\";s:60:\"product/[^/]+/attachment/([^/]+)/comment-page-([0-9]{1,})/?$\";s:50:\"index.php?attachment=$matches[1]&cpage=$matches[2]\";s:41:\"product/[^/]+/attachment/([^/]+)/embed/?$\";s:43:\"index.php?attachment=$matches[1]&embed=true\";s:24:\"product/([^/]+)/embed/?$\";s:40:\"index.php?product=$matches[1]&embed=true\";s:28:\"product/([^/]+)/trackback/?$\";s:34:\"index.php?product=$matches[1]&tb=1\";s:48:\"product/([^/]+)/feed/(feed|rdf|rss|rss2|atom)/?$\";s:46:\"index.php?product=$matches[1]&feed=$matches[2]\";s:43:\"product/([^/]+)/(feed|rdf|rss|rss2|atom)/?$\";s:46:\"index.php?product=$matches[1]&feed=$matches[2]\";s:36:\"product/([^/]+)/page/?([0-9]{1,})/?$\";s:47:\"index.php?product=$matches[1]&paged=$matches[2]\";s:43:\"product/([^/]+)/comment-page-([0-9]{1,})/?$\";s:47:\"index.php?product=$matches[1]&cpage=$matches[2]\";s:44:\"product/([^/]+)/wc/file/transient(/(.*))?/?$\";s:59:\"index.php?product=$matches[1]&wc/file/transient=$matches[3]\";s:33:\"product/([^/]+)/wc-api(/(.*))?/?$\";s:48:\"index.php?product=$matches[1]&wc-api=$matches[3]\";s:50:\"product/[^/]+/([^/]+)/wc/file/transient(/(.*))?/?$\";s:62:\"index.php?attachment=$matches[1]&wc/file/transient=$matches[3]\";s:61:\"product/[^/]+/attachment/([^/]+)/wc/file/transient(/(.*))?/?$\";s:62:\"index.php?attachment=$matches[1]&wc/file/transient=$matches[3]\";s:39:\"product/[^/]+/([^/]+)/wc-api(/(.*))?/?$\";s:51:\"index.php?attachment=$matches[1]&wc-api=$matches[3]\";s:50:\"product/[^/]+/attachment/([^/]+)/wc-api(/(.*))?/?$\";s:51:\"index.php?attachment=$matches[1]&wc-api=$matches[3]\";s:32:\"product/([^/]+)(?:/([0-9]+))?/?$\";s:46:\"index.php?product=$matches[1]&page=$matches[2]\";s:24:\"product/[^/]+/([^/]+)/?$\";s:32:\"index.php?attachment=$matches[1]\";s:34:\"product/[^/]+/([^/]+)/trackback/?$\";s:37:\"index.php?attachment=$matches[1]&tb=1\";s:54:\"product/[^/]+/([^/]+)/feed/(feed|rdf|rss|rss2|atom)/?$\";s:49:\"index.php?attachment=$matches[1]&feed=$matches[2]\";s:49:\"product/[^/]+/([^/]+)/(feed|rdf|rss|rss2|atom)/?$\";s:49:\"index.php?attachment=$matches[1]&feed=$matches[2]\";s:49:\"product/[^/]+/([^/]+)/comment-page-([0-9]{1,})/?$\";s:50:\"index.php?attachment=$matches[1]&cpage=$matches[2]\";s:30:\"product/[^/]+/([^/]+)/embed/?$\";s:43:\"index.php?attachment=$matches[1]&embed=true\";s:12:\"robots\\.txt$\";s:18:\"index.php?robots=1\";s:13:\"favicon\\.ico$\";s:19:\"index.php?favicon=1\";s:12:\"sitemap\\.xml\";s:23:\"index.php?sitemap=index\";s:48:\".*wp-(atom|rdf|rss|rss2|feed|commentsrss2)\\.php$\";s:18:\"index.php?feed=old\";s:20:\".*wp-app\\.php(/.*)?$\";s:19:\"index.php?error=403\";s:18:\".*wp-register.php$\";s:23:\"index.php?register=true\";s:32:\"feed/(feed|rdf|rss|rss2|atom)/?$\";s:27:\"index.php?&feed=$matches[1]\";s:27:\"(feed|rdf|rss|rss2|atom)/?$\";s:27:\"index.php?&feed=$matches[1]\";s:8:\"embed/?$\";s:21:\"index.php?&embed=true\";s:20:\"page/?([0-9]{1,})/?$\";s:28:\"index.php?&paged=$matches[1]\";s:28:\"wc/file/transient(/(.*))?/?$\";s:40:\"index.php?&wc/file/transient=$matches[2]\";s:17:\"wc-api(/(.*))?/?$\";s:29:\"index.php?&wc-api=$matches[2]\";s:41:\"comments/feed/(feed|rdf|rss|rss2|atom)/?$\";s:42:\"index.php?&feed=$matches[1]&withcomments=1\";s:36:\"comments/(feed|rdf|rss|rss2|atom)/?$\";s:42:\"index.php?&feed=$matches[1]&withcomments=1\";s:17:\"comments/embed/?$\";s:21:\"index.php?&embed=true\";s:37:\"comments/wc/file/transient(/(.*))?/?$\";s:40:\"index.php?&wc/file/transient=$matches[2]\";s:26:\"comments/wc-api(/(.*))?/?$\";s:29:\"index.php?&wc-api=$matches[2]\";s:44:\"search/(.+)/feed/(feed|rdf|rss|rss2|atom)/?$\";s:40:\"index.php?s=$matches[1]&feed=$matches[2]\";s:39:\"search/(.+)/(feed|rdf|rss|rss2|atom)/?$\";s:40:\"index.php?s=$matches[1]&feed=$matches[2]\";s:20:\"search/(.+)/embed/?$\";s:34:\"index.php?s=$matches[1]&embed=true\";s:32:\"search/(.+)/page/?([0-9]{1,})/?$\";s:41:\"index.php?s=$matches[1]&paged=$matches[2]\";s:40:\"search/(.+)/wc/file/transient(/(.*))?/?$\";s:53:\"index.php?s=$matches[1]&wc/file/transient=$matches[3]\";s:29:\"search/(.+)/wc-api(/(.*))?/?$\";s:42:\"index.php?s=$matches[1]&wc-api=$matches[3]\";s:14:\"search/(.+)/?$\";s:23:\"index.php?s=$matches[1]\";s:47:\"author/([^/]+)/feed/(feed|rdf|rss|rss2|atom)/?$\";s:50:\"index.php?author_name=$matches[1]&feed=$matches[2]\";s:42:\"author/([^/]+)/(feed|rdf|rss|rss2|atom)/?$\";s:50:\"index.php?author_name=$matches[1]&feed=$matches[2]\";s:23:\"author/([^/]+)/embed/?$\";s:44:\"index.php?author_name=$matches[1]&embed=true\";s:35:\"author/([^/]+)/page/?([0-9]{1,})/?$\";s:51:\"index.php?author_name=$matches[1]&paged=$matches[2]\";s:43:\"author/([^/]+)/wc/file/transient(/(.*))?/?$\";s:63:\"index.php?author_name=$matches[1]&wc/file/transient=$matches[3]\";s:32:\"author/([^/]+)/wc-api(/(.*))?/?$\";s:52:\"index.php?author_name=$matches[1]&wc-api=$matches[3]\";s:17:\"author/([^/]+)/?$\";s:33:\"index.php?author_name=$matches[1]\";s:69:\"([0-9]{4})/([0-9]{1,2})/([0-9]{1,2})/feed/(feed|rdf|rss|rss2|atom)/?$\";s:80:\"index.php?year=$matches[1]&monthnum=$matches[2]&day=$matches[3]&feed=$matches[4]\";s:64:\"([0-9]{4})/([0-9]{1,2})/([0-9]{1,2})/(feed|rdf|rss|rss2|atom)/?$\";s:80:\"index.php?year=$matches[1]&monthnum=$matches[2]&day=$matches[3]&feed=$matches[4]\";s:45:\"([0-9]{4})/([0-9]{1,2})/([0-9]{1,2})/embed/?$\";s:74:\"index.php?year=$matches[1]&monthnum=$matches[2]&day=$matches[3]&embed=true\";s:57:\"([0-9]{4})/([0-9]{1,2})/([0-9]{1,2})/page/?([0-9]{1,})/?$\";s:81:\"index.php?year=$matches[1]&monthnum=$matches[2]&day=$matches[3]&paged=$matches[4]\";s:65:\"([0-9]{4})/([0-9]{1,2})/([0-9]{1,2})/wc/file/transient(/(.*))?/?$\";s:93:\"index.php?year=$matches[1]&monthnum=$matches[2]&day=$matches[3]&wc/file/transient=$matches[5]\";s:54:\"([0-9]{4})/([0-9]{1,2})/([0-9]{1,2})/wc-api(/(.*))?/?$\";s:82:\"index.php?year=$matches[1]&monthnum=$matches[2]&day=$matches[3]&wc-api=$matches[5]\";s:39:\"([0-9]{4})/([0-9]{1,2})/([0-9]{1,2})/?$\";s:63:\"index.php?year=$matches[1]&monthnum=$matches[2]&day=$matches[3]\";s:56:\"([0-9]{4})/([0-9]{1,2})/feed/(feed|rdf|rss|rss2|atom)/?$\";s:64:\"index.php?year=$matches[1]&monthnum=$matches[2]&feed=$matches[3]\";s:51:\"([0-9]{4})/([0-9]{1,2})/(feed|rdf|rss|rss2|atom)/?$\";s:64:\"index.php?year=$matches[1]&monthnum=$matches[2]&feed=$matches[3]\";s:32:\"([0-9]{4})/([0-9]{1,2})/embed/?$\";s:58:\"index.php?year=$matches[1]&monthnum=$matches[2]&embed=true\";s:44:\"([0-9]{4})/([0-9]{1,2})/page/?([0-9]{1,})/?$\";s:65:\"index.php?year=$matches[1]&monthnum=$matches[2]&paged=$matches[3]\";s:52:\"([0-9]{4})/([0-9]{1,2})/wc/file/transient(/(.*))?/?$\";s:77:\"index.php?year=$matches[1]&monthnum=$matches[2]&wc/file/transient=$matches[4]\";s:41:\"([0-9]{4})/([0-9]{1,2})/wc-api(/(.*))?/?$\";s:66:\"index.php?year=$matches[1]&monthnum=$matches[2]&wc-api=$matches[4]\";s:26:\"([0-9]{4})/([0-9]{1,2})/?$\";s:47:\"index.php?year=$matches[1]&monthnum=$matches[2]\";s:43:\"([0-9]{4})/feed/(feed|rdf|rss|rss2|atom)/?$\";s:43:\"index.php?year=$matches[1]&feed=$matches[2]\";s:38:\"([0-9]{4})/(feed|rdf|rss|rss2|atom)/?$\";s:43:\"index.php?year=$matches[1]&feed=$matches[2]\";s:19:\"([0-9]{4})/embed/?$\";s:37:\"index.php?year=$matches[1]&embed=true\";s:31:\"([0-9]{4})/page/?([0-9]{1,})/?$\";s:44:\"index.php?year=$matches[1]&paged=$matches[2]\";s:39:\"([0-9]{4})/wc/file/transient(/(.*))?/?$\";s:56:\"index.php?year=$matches[1]&wc/file/transient=$matches[3]\";s:28:\"([0-9]{4})/wc-api(/(.*))?/?$\";s:45:\"index.php?year=$matches[1]&wc-api=$matches[3]\";s:13:\"([0-9]{4})/?$\";s:26:\"index.php?year=$matches[1]\";s:27:\".?.+?/attachment/([^/]+)/?$\";s:32:\"index.php?attachment=$matches[1]\";s:37:\".?.+?/attachment/([^/]+)/trackback/?$\";s:37:\"index.php?attachment=$matches[1]&tb=1\";s:57:\".?.+?/attachment/([^/]+)/feed/(feed|rdf|rss|rss2|atom)/?$\";s:49:\"index.php?attachment=$matches[1]&feed=$matches[2]\";s:52:\".?.+?/attachment/([^/]+)/(feed|rdf|rss|rss2|atom)/?$\";s:49:\"index.php?attachment=$matches[1]&feed=$matches[2]\";s:52:\".?.+?/attachment/([^/]+)/comment-page-([0-9]{1,})/?$\";s:50:\"index.php?attachment=$matches[1]&cpage=$matches[2]\";s:33:\".?.+?/attachment/([^/]+)/embed/?$\";s:43:\"index.php?attachment=$matches[1]&embed=true\";s:16:\"(.?.+?)/embed/?$\";s:41:\"index.php?pagename=$matches[1]&embed=true\";s:20:\"(.?.+?)/trackback/?$\";s:35:\"index.php?pagename=$matches[1]&tb=1\";s:40:\"(.?.+?)/feed/(feed|rdf|rss|rss2|atom)/?$\";s:47:\"index.php?pagename=$matches[1]&feed=$matches[2]\";s:35:\"(.?.+?)/(feed|rdf|rss|rss2|atom)/?$\";s:47:\"index.php?pagename=$matches[1]&feed=$matches[2]\";s:28:\"(.?.+?)/page/?([0-9]{1,})/?$\";s:48:\"index.php?pagename=$matches[1]&paged=$matches[2]\";s:35:\"(.?.+?)/comment-page-([0-9]{1,})/?$\";s:48:\"index.php?pagename=$matches[1]&cpage=$matches[2]\";s:36:\"(.?.+?)/wc/file/transient(/(.*))?/?$\";s:60:\"index.php?pagename=$matches[1]&wc/file/transient=$matches[3]\";s:25:\"(.?.+?)/wc-api(/(.*))?/?$\";s:49:\"index.php?pagename=$matches[1]&wc-api=$matches[3]\";s:28:\"(.?.+?)/order-pay(/(.*))?/?$\";s:52:\"index.php?pagename=$matches[1]&order-pay=$matches[3]\";s:33:\"(.?.+?)/order-received(/(.*))?/?$\";s:57:\"index.php?pagename=$matches[1]&order-received=$matches[3]\";s:25:\"(.?.+?)/orders(/(.*))?/?$\";s:49:\"index.php?pagename=$matches[1]&orders=$matches[3]\";s:29:\"(.?.+?)/view-order(/(.*))?/?$\";s:53:\"index.php?pagename=$matches[1]&view-order=$matches[3]\";s:28:\"(.?.+?)/downloads(/(.*))?/?$\";s:52:\"index.php?pagename=$matches[1]&downloads=$matches[3]\";s:31:\"(.?.+?)/edit-account(/(.*))?/?$\";s:55:\"index.php?pagename=$matches[1]&edit-account=$matches[3]\";s:31:\"(.?.+?)/edit-address(/(.*))?/?$\";s:55:\"index.php?pagename=$matches[1]&edit-address=$matches[3]\";s:34:\"(.?.+?)/payment-methods(/(.*))?/?$\";s:58:\"index.php?pagename=$matches[1]&payment-methods=$matches[3]\";s:32:\"(.?.+?)/lost-password(/(.*))?/?$\";s:56:\"index.php?pagename=$matches[1]&lost-password=$matches[3]\";s:34:\"(.?.+?)/customer-logout(/(.*))?/?$\";s:58:\"index.php?pagename=$matches[1]&customer-logout=$matches[3]\";s:37:\"(.?.+?)/add-payment-method(/(.*))?/?$\";s:61:\"index.php?pagename=$matches[1]&add-payment-method=$matches[3]\";s:40:\"(.?.+?)/delete-payment-method(/(.*))?/?$\";s:64:\"index.php?pagename=$matches[1]&delete-payment-method=$matches[3]\";s:45:\"(.?.+?)/set-default-payment-method(/(.*))?/?$\";s:69:\"index.php?pagename=$matches[1]&set-default-payment-method=$matches[3]\";s:42:\".?.+?/([^/]+)/wc/file/transient(/(.*))?/?$\";s:62:\"index.php?attachment=$matches[1]&wc/file/transient=$matches[3]\";s:53:\".?.+?/attachment/([^/]+)/wc/file/transient(/(.*))?/?$\";s:62:\"index.php?attachment=$matches[1]&wc/file/transient=$matches[3]\";s:31:\".?.+?/([^/]+)/wc-api(/(.*))?/?$\";s:51:\"index.php?attachment=$matches[1]&wc-api=$matches[3]\";s:42:\".?.+?/attachment/([^/]+)/wc-api(/(.*))?/?$\";s:51:\"index.php?attachment=$matches[1]&wc-api=$matches[3]\";s:24:\"(.?.+?)(?:/([0-9]+))?/?$\";s:47:\"index.php?pagename=$matches[1]&page=$matches[2]\";s:27:\"[^/]+/attachment/([^/]+)/?$\";s:32:\"index.php?attachment=$matches[1]\";s:37:\"[^/]+/attachment/([^/]+)/trackback/?$\";s:37:\"index.php?attachment=$matches[1]&tb=1\";s:57:\"[^/]+/attachment/([^/]+)/feed/(feed|rdf|rss|rss2|atom)/?$\";s:49:\"index.php?attachment=$matches[1]&feed=$matches[2]\";s:52:\"[^/]+/attachment/([^/]+)/(feed|rdf|rss|rss2|atom)/?$\";s:49:\"index.php?attachment=$matches[1]&feed=$matches[2]\";s:52:\"[^/]+/attachment/([^/]+)/comment-page-([0-9]{1,})/?$\";s:50:\"index.php?attachment=$matches[1]&cpage=$matches[2]\";s:33:\"[^/]+/attachment/([^/]+)/embed/?$\";s:43:\"index.php?attachment=$matches[1]&embed=true\";s:16:\"([^/]+)/embed/?$\";s:37:\"index.php?name=$matches[1]&embed=true\";s:20:\"([^/]+)/trackback/?$\";s:31:\"index.php?name=$matches[1]&tb=1\";s:40:\"([^/]+)/feed/(feed|rdf|rss|rss2|atom)/?$\";s:43:\"index.php?name=$matches[1]&feed=$matches[2]\";s:35:\"([^/]+)/(feed|rdf|rss|rss2|atom)/?$\";s:43:\"index.php?name=$matches[1]&feed=$matches[2]\";s:28:\"([^/]+)/page/?([0-9]{1,})/?$\";s:44:\"index.php?name=$matches[1]&paged=$matches[2]\";s:35:\"([^/]+)/comment-page-([0-9]{1,})/?$\";s:44:\"index.php?name=$matches[1]&cpage=$matches[2]\";s:36:\"([^/]+)/wc/file/transient(/(.*))?/?$\";s:56:\"index.php?name=$matches[1]&wc/file/transient=$matches[3]\";s:25:\"([^/]+)/wc-api(/(.*))?/?$\";s:45:\"index.php?name=$matches[1]&wc-api=$matches[3]\";s:42:\"[^/]+/([^/]+)/wc/file/transient(/(.*))?/?$\";s:62:\"index.php?attachment=$matches[1]&wc/file/transient=$matches[3]\";s:53:\"[^/]+/attachment/([^/]+)/wc/file/transient(/(.*))?/?$\";s:62:\"index.php?attachment=$matches[1]&wc/file/transient=$matches[3]\";s:31:\"[^/]+/([^/]+)/wc-api(/(.*))?/?$\";s:51:\"index.php?attachment=$matches[1]&wc-api=$matches[3]\";s:42:\"[^/]+/attachment/([^/]+)/wc-api(/(.*))?/?$\";s:51:\"index.php?attachment=$matches[1]&wc-api=$matches[3]\";s:24:\"([^/]+)(?:/([0-9]+))?/?$\";s:43:\"index.php?name=$matches[1]&page=$matches[2]\";s:16:\"[^/]+/([^/]+)/?$\";s:32:\"index.php?attachment=$matches[1]\";s:26:\"[^/]+/([^/]+)/trackback/?$\";s:37:\"index.php?attachment=$matches[1]&tb=1\";s:46:\"[^/]+/([^/]+)/feed/(feed|rdf|rss|rss2|atom)/?$\";s:49:\"index.php?attachment=$matches[1]&feed=$matches[2]\";s:41:\"[^/]+/([^/]+)/(feed|rdf|rss|rss2|atom)/?$\";s:49:\"index.php?attachment=$matches[1]&feed=$matches[2]\";s:41:\"[^/]+/([^/]+)/comment-page-([0-9]{1,})/?$\";s:50:\"index.php?attachment=$matches[1]&cpage=$matches[2]\";s:22:\"[^/]+/([^/]+)/embed/?$\";s:43:\"index.php?attachment=$matches[1]&embed=true\";}','on'),(31,'hack_file','0','on'),(32,'blog_charset','UTF-8','on'),(33,'moderation_keys','','off'),(34,'active_plugins','a:1:{i:0;s:27:\"woocommerce/woocommerce.php\";}','on'),(35,'category_base','','on'),(36,'ping_sites','https://rpc.pingomatic.com/','on'),(37,'comment_max_links','2','on'),(38,'gmt_offset','0','on'),(39,'default_email_category','1','on'),(40,'recently_edited','','off'),(41,'template','twentytwentyfive','on'),(42,'stylesheet','twentytwentyfive','on'),(43,'comment_registration','0','on'),(44,'html_type','text/html','on'),(45,'use_trackback','0','on'),(46,'default_role','subscriber','on'),(47,'db_version','61833','on'),(48,'uploads_use_yearmonth_folders','1','on'),(49,'upload_path','','on'),(50,'blog_public','1','on'),(51,'default_link_category','2','on'),(52,'show_on_front','posts','on'),(53,'tag_base','','on'),(54,'show_avatars','1','on'),(55,'avatar_rating','G','on'),(56,'upload_url_path','','on'),(57,'thumbnail_size_w','150','on'),(58,'thumbnail_size_h','150','on'),(59,'thumbnail_crop','1','on'),(60,'medium_size_w','300','on'),(61,'medium_size_h','300','on'),(62,'avatar_default','mystery','on'),(63,'large_size_w','1024','on'),(64,'large_size_h','1024','on'),(65,'image_default_link_type','none','on'),(66,'image_default_size','','on'),(67,'image_default_align','','on'),(68,'close_comments_for_old_posts','0','on'),(69,'close_comments_days_old','14','on'),(70,'thread_comments','1','on'),(71,'thread_comments_depth','5','on'),(72,'page_comments','0','on'),(73,'comments_per_page','50','on'),(74,'default_comments_page','newest','on'),(75,'comment_order','asc','on'),(76,'sticky_posts','a:0:{}','on'),(77,'widget_categories','a:0:{}','on'),(78,'widget_text','a:0:{}','on'),(79,'widget_rss','a:0:{}','on'),(80,'uninstall_plugins','a:0:{}','off'),(81,'timezone_string','','on'),(82,'page_for_posts','0','on'),(83,'page_on_front','0','on'),(84,'default_post_format','0','on'),(85,'link_manager_enabled','0','on'),(86,'finished_splitting_shared_terms','1','on'),(87,'site_icon','0','on'),(88,'medium_large_size_w','768','on'),(89,'medium_large_size_h','0','on'),(90,'wp_page_for_privacy_policy','3','on'),(91,'show_comments_cookies_opt_in','1','on'),(92,'admin_email_lifespan','1808605051','on'),(93,'disallowed_keys','','off'),(94,'comment_previously_approved','1','on'),(95,'auto_plugin_theme_update_emails','a:0:{}','off'),(96,'auto_update_core_dev','enabled','on'),(97,'auto_update_core_minor','enabled','on'),(98,'auto_update_core_major','enabled','on'),(99,'wp_force_deactivated_plugins','a:0:{}','on'),(100,'wp_attachment_pages_enabled','0','on'),(101,'wp_notes_notify','1','on'),(102,'initial_db_version','61833','on'),(103,'wp_user_roles','a:7:{s:13:\"administrator\";a:2:{s:4:\"name\";s:13:\"Administrator\";s:12:\"capabilities\";a:115:{s:13:\"switch_themes\";b:1;s:11:\"edit_themes\";b:1;s:16:\"activate_plugins\";b:1;s:12:\"edit_plugins\";b:1;s:10:\"edit_users\";b:1;s:10:\"edit_files\";b:1;s:14:\"manage_options\";b:1;s:17:\"moderate_comments\";b:1;s:17:\"manage_categories\";b:1;s:12:\"manage_links\";b:1;s:12:\"upload_files\";b:1;s:6:\"import\";b:1;s:15:\"unfiltered_html\";b:1;s:10:\"edit_posts\";b:1;s:17:\"edit_others_posts\";b:1;s:20:\"edit_published_posts\";b:1;s:13:\"publish_posts\";b:1;s:10:\"edit_pages\";b:1;s:4:\"read\";b:1;s:8:\"level_10\";b:1;s:7:\"level_9\";b:1;s:7:\"level_8\";b:1;s:7:\"level_7\";b:1;s:7:\"level_6\";b:1;s:7:\"level_5\";b:1;s:7:\"level_4\";b:1;s:7:\"level_3\";b:1;s:7:\"level_2\";b:1;s:7:\"level_1\";b:1;s:7:\"level_0\";b:1;s:17:\"edit_others_pages\";b:1;s:20:\"edit_published_pages\";b:1;s:13:\"publish_pages\";b:1;s:12:\"delete_pages\";b:1;s:19:\"delete_others_pages\";b:1;s:22:\"delete_published_pages\";b:1;s:12:\"delete_posts\";b:1;s:19:\"delete_others_posts\";b:1;s:22:\"delete_published_posts\";b:1;s:20:\"delete_private_posts\";b:1;s:18:\"edit_private_posts\";b:1;s:18:\"read_private_posts\";b:1;s:20:\"delete_private_pages\";b:1;s:18:\"edit_private_pages\";b:1;s:18:\"read_private_pages\";b:1;s:12:\"delete_users\";b:1;s:12:\"create_users\";b:1;s:17:\"unfiltered_upload\";b:1;s:14:\"edit_dashboard\";b:1;s:14:\"update_plugins\";b:1;s:14:\"delete_plugins\";b:1;s:15:\"install_plugins\";b:1;s:13:\"update_themes\";b:1;s:14:\"install_themes\";b:1;s:11:\"update_core\";b:1;s:10:\"list_users\";b:1;s:12:\"remove_users\";b:1;s:13:\"promote_users\";b:1;s:18:\"edit_theme_options\";b:1;s:13:\"delete_themes\";b:1;s:6:\"export\";b:1;s:18:\"manage_woocommerce\";b:1;s:16:\"create_customers\";b:1;s:24:\"view_woocommerce_reports\";b:1;s:12:\"edit_product\";b:1;s:12:\"read_product\";b:1;s:14:\"delete_product\";b:1;s:13:\"edit_products\";b:1;s:20:\"edit_others_products\";b:1;s:16:\"publish_products\";b:1;s:21:\"read_private_products\";b:1;s:15:\"delete_products\";b:1;s:23:\"delete_private_products\";b:1;s:25:\"delete_published_products\";b:1;s:22:\"delete_others_products\";b:1;s:21:\"edit_private_products\";b:1;s:23:\"edit_published_products\";b:1;s:20:\"manage_product_terms\";b:1;s:18:\"edit_product_terms\";b:1;s:20:\"delete_product_terms\";b:1;s:20:\"assign_product_terms\";b:1;s:15:\"edit_shop_order\";b:1;s:15:\"read_shop_order\";b:1;s:17:\"delete_shop_order\";b:1;s:16:\"edit_shop_orders\";b:1;s:23:\"edit_others_shop_orders\";b:1;s:19:\"publish_shop_orders\";b:1;s:24:\"read_private_shop_orders\";b:1;s:18:\"delete_shop_orders\";b:1;s:26:\"delete_private_shop_orders\";b:1;s:28:\"delete_published_shop_orders\";b:1;s:25:\"delete_others_shop_orders\";b:1;s:24:\"edit_private_shop_orders\";b:1;s:26:\"edit_published_shop_orders\";b:1;s:23:\"manage_shop_order_terms\";b:1;s:21:\"edit_shop_order_terms\";b:1;s:23:\"delete_shop_order_terms\";b:1;s:23:\"assign_shop_order_terms\";b:1;s:16:\"edit_shop_coupon\";b:1;s:16:\"read_shop_coupon\";b:1;s:18:\"delete_shop_coupon\";b:1;s:17:\"edit_shop_coupons\";b:1;s:24:\"edit_others_shop_coupons\";b:1;s:20:\"publish_shop_coupons\";b:1;s:25:\"read_private_shop_coupons\";b:1;s:19:\"delete_shop_coupons\";b:1;s:27:\"delete_private_shop_coupons\";b:1;s:29:\"delete_published_shop_coupons\";b:1;s:26:\"delete_others_shop_coupons\";b:1;s:25:\"edit_private_shop_coupons\";b:1;s:27:\"edit_published_shop_coupons\";b:1;s:24:\"manage_shop_coupon_terms\";b:1;s:22:\"edit_shop_coupon_terms\";b:1;s:24:\"delete_shop_coupon_terms\";b:1;s:24:\"assign_shop_coupon_terms\";b:1;}}s:6:\"editor\";a:2:{s:4:\"name\";s:6:\"Editor\";s:12:\"capabilities\";a:34:{s:17:\"moderate_comments\";b:1;s:17:\"manage_categories\";b:1;s:12:\"manage_links\";b:1;s:12:\"upload_files\";b:1;s:15:\"unfiltered_html\";b:1;s:10:\"edit_posts\";b:1;s:17:\"edit_others_posts\";b:1;s:20:\"edit_published_posts\";b:1;s:13:\"publish_posts\";b:1;s:10:\"edit_pages\";b:1;s:4:\"read\";b:1;s:7:\"level_7\";b:1;s:7:\"level_6\";b:1;s:7:\"level_5\";b:1;s:7:\"level_4\";b:1;s:7:\"level_3\";b:1;s:7:\"level_2\";b:1;s:7:\"level_1\";b:1;s:7:\"level_0\";b:1;s:17:\"edit_others_pages\";b:1;s:20:\"edit_published_pages\";b:1;s:13:\"publish_pages\";b:1;s:12:\"delete_pages\";b:1;s:19:\"delete_others_pages\";b:1;s:22:\"delete_published_pages\";b:1;s:12:\"delete_posts\";b:1;s:19:\"delete_others_posts\";b:1;s:22:\"delete_published_posts\";b:1;s:20:\"delete_private_posts\";b:1;s:18:\"edit_private_posts\";b:1;s:18:\"read_private_posts\";b:1;s:20:\"delete_private_pages\";b:1;s:18:\"edit_private_pages\";b:1;s:18:\"read_private_pages\";b:1;}}s:6:\"author\";a:2:{s:4:\"name\";s:6:\"Author\";s:12:\"capabilities\";a:10:{s:12:\"upload_files\";b:1;s:10:\"edit_posts\";b:1;s:20:\"edit_published_posts\";b:1;s:13:\"publish_posts\";b:1;s:4:\"read\";b:1;s:7:\"level_2\";b:1;s:7:\"level_1\";b:1;s:7:\"level_0\";b:1;s:12:\"delete_posts\";b:1;s:22:\"delete_published_posts\";b:1;}}s:11:\"contributor\";a:2:{s:4:\"name\";s:11:\"Contributor\";s:12:\"capabilities\";a:5:{s:10:\"edit_posts\";b:1;s:4:\"read\";b:1;s:7:\"level_1\";b:1;s:7:\"level_0\";b:1;s:12:\"delete_posts\";b:1;}}s:10:\"subscriber\";a:2:{s:4:\"name\";s:10:\"Subscriber\";s:12:\"capabilities\";a:2:{s:4:\"read\";b:1;s:7:\"level_0\";b:1;}}s:8:\"customer\";a:2:{s:4:\"name\";s:8:\"Customer\";s:12:\"capabilities\";a:1:{s:4:\"read\";b:1;}}s:12:\"shop_manager\";a:2:{s:4:\"name\";s:12:\"Shop manager\";s:12:\"capabilities\";a:93:{s:7:\"level_9\";b:1;s:7:\"level_8\";b:1;s:7:\"level_7\";b:1;s:7:\"level_6\";b:1;s:7:\"level_5\";b:1;s:7:\"level_4\";b:1;s:7:\"level_3\";b:1;s:7:\"level_2\";b:1;s:7:\"level_1\";b:1;s:7:\"level_0\";b:1;s:4:\"read\";b:1;s:18:\"read_private_pages\";b:1;s:18:\"read_private_posts\";b:1;s:10:\"edit_posts\";b:1;s:10:\"edit_pages\";b:1;s:20:\"edit_published_posts\";b:1;s:20:\"edit_published_pages\";b:1;s:18:\"edit_private_pages\";b:1;s:18:\"edit_private_posts\";b:1;s:17:\"edit_others_posts\";b:1;s:17:\"edit_others_pages\";b:1;s:13:\"publish_posts\";b:1;s:13:\"publish_pages\";b:1;s:12:\"delete_posts\";b:1;s:12:\"delete_pages\";b:1;s:20:\"delete_private_pages\";b:1;s:20:\"delete_private_posts\";b:1;s:22:\"delete_published_pages\";b:1;s:22:\"delete_published_posts\";b:1;s:19:\"delete_others_posts\";b:1;s:19:\"delete_others_pages\";b:1;s:17:\"manage_categories\";b:1;s:12:\"manage_links\";b:1;s:17:\"moderate_comments\";b:1;s:12:\"upload_files\";b:1;s:6:\"export\";b:1;s:6:\"import\";b:1;s:10:\"list_users\";b:1;s:18:\"edit_theme_options\";b:1;s:18:\"manage_woocommerce\";b:1;s:16:\"create_customers\";b:1;s:24:\"view_woocommerce_reports\";b:1;s:12:\"edit_product\";b:1;s:12:\"read_product\";b:1;s:14:\"delete_product\";b:1;s:13:\"edit_products\";b:1;s:20:\"edit_others_products\";b:1;s:16:\"publish_products\";b:1;s:21:\"read_private_products\";b:1;s:15:\"delete_products\";b:1;s:23:\"delete_private_products\";b:1;s:25:\"delete_published_products\";b:1;s:22:\"delete_others_products\";b:1;s:21:\"edit_private_products\";b:1;s:23:\"edit_published_products\";b:1;s:20:\"manage_product_terms\";b:1;s:18:\"edit_product_terms\";b:1;s:20:\"delete_product_terms\";b:1;s:20:\"assign_product_terms\";b:1;s:15:\"edit_shop_order\";b:1;s:15:\"read_shop_order\";b:1;s:17:\"delete_shop_order\";b:1;s:16:\"edit_shop_orders\";b:1;s:23:\"edit_others_shop_orders\";b:1;s:19:\"publish_shop_orders\";b:1;s:24:\"read_private_shop_orders\";b:1;s:18:\"delete_shop_orders\";b:1;s:26:\"delete_private_shop_orders\";b:1;s:28:\"delete_published_shop_orders\";b:1;s:25:\"delete_others_shop_orders\";b:1;s:24:\"edit_private_shop_orders\";b:1;s:26:\"edit_published_shop_orders\";b:1;s:23:\"manage_shop_order_terms\";b:1;s:21:\"edit_shop_order_terms\";b:1;s:23:\"delete_shop_order_terms\";b:1;s:23:\"assign_shop_order_terms\";b:1;s:16:\"edit_shop_coupon\";b:1;s:16:\"read_shop_coupon\";b:1;s:18:\"delete_shop_coupon\";b:1;s:17:\"edit_shop_coupons\";b:1;s:24:\"edit_others_shop_coupons\";b:1;s:20:\"publish_shop_coupons\";b:1;s:25:\"read_private_shop_coupons\";b:1;s:19:\"delete_shop_coupons\";b:1;s:27:\"delete_private_shop_coupons\";b:1;s:29:\"delete_published_shop_coupons\";b:1;s:26:\"delete_others_shop_coupons\";b:1;s:25:\"edit_private_shop_coupons\";b:1;s:27:\"edit_published_shop_coupons\";b:1;s:24:\"manage_shop_coupon_terms\";b:1;s:22:\"edit_shop_coupon_terms\";b:1;s:24:\"delete_shop_coupon_terms\";b:1;s:24:\"assign_shop_coupon_terms\";b:1;}}}','on'),(104,'fresh_site','1','off'),(105,'user_count','3','off'),(106,'widget_block','a:6:{i:2;a:1:{s:7:\"content\";s:19:\"<!-- wp:search /-->\";}i:3;a:1:{s:7:\"content\";s:154:\"<!-- wp:group --><div class=\"wp-block-group\"><!-- wp:heading --><h2>Recent Posts</h2><!-- /wp:heading --><!-- wp:latest-posts /--></div><!-- /wp:group -->\";}i:4;a:1:{s:7:\"content\";s:227:\"<!-- wp:group --><div class=\"wp-block-group\"><!-- wp:heading --><h2>Recent Comments</h2><!-- /wp:heading --><!-- wp:latest-comments {\"displayAvatar\":false,\"displayDate\":false,\"displayExcerpt\":false} /--></div><!-- /wp:group -->\";}i:5;a:1:{s:7:\"content\";s:146:\"<!-- wp:group --><div class=\"wp-block-group\"><!-- wp:heading --><h2>Archives</h2><!-- /wp:heading --><!-- wp:archives /--></div><!-- /wp:group -->\";}i:6;a:1:{s:7:\"content\";s:150:\"<!-- wp:group --><div class=\"wp-block-group\"><!-- wp:heading --><h2>Categories</h2><!-- /wp:heading --><!-- wp:categories /--></div><!-- /wp:group -->\";}s:12:\"_multiwidget\";i:1;}','auto'),(107,'sidebars_widgets','a:4:{s:19:\"wp_inactive_widgets\";a:0:{}s:9:\"sidebar-1\";a:3:{i:0;s:7:\"block-2\";i:1;s:7:\"block-3\";i:2;s:7:\"block-4\";}s:9:\"sidebar-2\";a:2:{i:0;s:7:\"block-5\";i:1;s:7:\"block-6\";}s:13:\"array_version\";i:3;}','auto'),(108,'widget_pages','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(109,'widget_calendar','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(110,'widget_archives','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(111,'widget_media_audio','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(112,'widget_media_image','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(113,'widget_media_gallery','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(114,'widget_media_video','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(115,'widget_meta','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(116,'widget_search','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(117,'widget_recent-posts','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(118,'widget_recent-comments','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(119,'widget_tag_cloud','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(120,'widget_nav_menu','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(121,'widget_custom_html','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(123,'_site_transient_timeout_wp_theme_files_patterns-b24c4b64a1fe6f9f73313f730ddfc1cf','1793054866','off'),(124,'_site_transient_wp_theme_files_patterns-b24c4b64a1fe6f9f73313f730ddfc1cf','a:2:{s:7:\"version\";s:3:\"1.5\";s:8:\"patterns\";a:98:{s:21:\"banner-about-book.php\";a:4:{s:5:\"title\";s:28:\"Banner with book description\";s:4:\"slug\";s:34:\"twentytwentyfive/banner-about-book\";s:11:\"description\";s:66:\"Banner with book description and accompanying image for promotion.\";s:10:\"categories\";a:1:{i:0;s:6:\"banner\";}}s:28:\"banner-cover-big-heading.php\";a:4:{s:5:\"title\";s:22:\"Cover with big heading\";s:4:\"slug\";s:41:\"twentytwentyfive/banner-cover-big-heading\";s:11:\"description\";s:82:\"A full-width cover section with a large background image and an oversized heading.\";s:10:\"categories\";a:3:{i:0;s:6:\"banner\";i:1;s:5:\"about\";i:2;s:8:\"featured\";}}s:22:\"banner-intro-image.php\";a:4:{s:5:\"title\";s:49:\"Short heading and paragraph and image on the left\";s:4:\"slug\";s:35:\"twentytwentyfive/banner-intro-image\";s:11:\"description\";s:68:\"A Intro pattern with Short heading, paragraph and image on the left.\";s:10:\"categories\";a:2:{i:0;s:6:\"banner\";i:1;s:8:\"featured\";}}s:16:\"banner-intro.php\";a:4:{s:5:\"title\";s:35:\"Intro with left-aligned description\";s:4:\"slug\";s:29:\"twentytwentyfive/banner-intro\";s:11:\"description\";s:66:\"A large left-aligned heading with a brand name emphasized in bold.\";s:10:\"categories\";a:1:{i:0;s:6:\"banner\";}}s:17:\"banner-poster.php\";a:4:{s:5:\"title\";s:19:\"Poster-like section\";s:4:\"slug\";s:30:\"twentytwentyfive/banner-poster\";s:11:\"description\";s:78:\"A section that can be used as a banner or a landing page to announce an event.\";s:10:\"categories\";a:2:{i:0;s:6:\"banner\";i:1;s:5:\"media\";}}s:43:\"banner-with-description-and-images-grid.php\";a:4:{s:5:\"title\";s:39:\"Banner with description and images grid\";s:4:\"slug\";s:47:\"twentytwentyfive/banner-description-images-grid\";s:11:\"description\";s:75:\"A banner with a short paragraph, and two images displayed in a grid layout.\";s:10:\"categories\";a:2:{i:0;s:6:\"banner\";i:1;s:8:\"featured\";}}s:18:\"binding-format.php\";a:4:{s:5:\"title\";s:16:\"Post format name\";s:4:\"slug\";s:31:\"twentytwentyfive/binding-format\";s:11:\"description\";s:75:\"Prints the name of the post format with the help of the Block Bindings API.\";s:10:\"categories\";a:1:{i:0;s:28:\"twentytwentyfive_post-format\";}}s:12:\"comments.php\";a:5:{s:5:\"title\";s:8:\"Comments\";s:4:\"slug\";s:25:\"twentytwentyfive/comments\";s:11:\"description\";s:63:\"Comments area with comments list, pagination, and comment form.\";s:10:\"categories\";a:1:{i:0;s:4:\"text\";}s:10:\"blockTypes\";a:1:{i:0;s:13:\"core/comments\";}}s:32:\"contact-centered-social-link.php\";a:5:{s:5:\"title\";s:30:\"Centered link and social links\";s:4:\"slug\";s:45:\"twentytwentyfive/contact-centered-social-link\";s:11:\"description\";s:73:\"Centered contact section with a prominent message and social media links.\";s:10:\"categories\";a:1:{i:0;s:7:\"contact\";}s:8:\"keywords\";a:3:{i:0;s:7:\"contact\";i:1;s:3:\"faq\";i:2;s:9:\"questions\";}}s:26:\"contact-info-locations.php\";a:6:{s:5:\"title\";s:27:\"Contact, info and locations\";s:4:\"slug\";s:39:\"twentytwentyfive/contact-info-locations\";s:11:\"description\";s:78:\"Contact section with social media links, email, and multiple location details.\";s:13:\"viewportWidth\";i:1400;s:10:\"categories\";a:1:{i:0;s:7:\"contact\";}s:8:\"keywords\";a:2:{i:0;s:7:\"contact\";i:1;s:8:\"location\";}}s:29:\"contact-location-and-link.php\";a:4:{s:5:\"title\";s:25:\"Contact location and link\";s:4:\"slug\";s:42:\"twentytwentyfive/contact-location-and-link\";s:11:\"description\";s:89:\"Contact section with a location address, a directions link, and an image of the location.\";s:10:\"categories\";a:2:{i:0;s:7:\"contact\";i:1;s:8:\"featured\";}}s:18:\"cta-book-links.php\";a:4:{s:5:\"title\";s:30:\"Call to action with book links\";s:4:\"slug\";s:31:\"twentytwentyfive/cta-book-links\";s:11:\"description\";s:74:\"A call to action section with links to get the book in different websites.\";s:10:\"categories\";a:1:{i:0;s:14:\"call-to-action\";}}s:22:\"cta-book-locations.php\";a:4:{s:5:\"title\";s:29:\"Call to action with locations\";s:4:\"slug\";s:35:\"twentytwentyfive/cta-book-locations\";s:11:\"description\";s:82:\"A call to action section with links to get the book in the most popular locations.\";s:10:\"categories\";a:1:{i:0;s:14:\"call-to-action\";}}s:24:\"cta-centered-heading.php\";a:4:{s:5:\"title\";s:16:\"Centered heading\";s:4:\"slug\";s:37:\"twentytwentyfive/cta-centered-heading\";s:11:\"description\";s:53:\"A hero with a centered heading, paragraph and button.\";s:10:\"categories\";a:1:{i:0;s:14:\"call-to-action\";}}s:19:\"cta-events-list.php\";a:4:{s:5:\"title\";s:11:\"Events list\";s:4:\"slug\";s:32:\"twentytwentyfive/cta-events-list\";s:11:\"description\";s:37:\"A list of events with call to action.\";s:10:\"categories\";a:1:{i:0;s:14:\"call-to-action\";}}s:26:\"cta-grid-products-link.php\";a:5:{s:5:\"title\";s:54:\"Call to action with grid layout with products and link\";s:4:\"slug\";s:39:\"twentytwentyfive/cta-grid-products-link\";s:11:\"description\";s:42:\"A call to action featuring product images.\";s:13:\"viewportWidth\";i:1400;s:10:\"categories\";a:2:{i:0;s:14:\"call-to-action\";i:1;s:8:\"featured\";}}s:22:\"cta-heading-search.php\";a:4:{s:5:\"title\";s:23:\"Heading and search form\";s:4:\"slug\";s:35:\"twentytwentyfive/cta-heading-search\";s:11:\"description\";s:54:\"Large heading with a search form for quick navigation.\";s:10:\"categories\";a:1:{i:0;s:14:\"call-to-action\";}}s:18:\"cta-newsletter.php\";a:5:{s:5:\"title\";s:18:\"Newsletter sign-up\";s:4:\"slug\";s:31:\"twentytwentyfive/cta-newsletter\";s:11:\"description\";s:0:\"\";s:10:\"categories\";a:1:{i:0;s:14:\"call-to-action\";}s:8:\"keywords\";a:2:{i:0;s:14:\"call-to-action\";i:1;s:10:\"newsletter\";}}s:15:\"event-3-col.php\";a:5:{s:5:\"title\";s:46:\"Events, 3 columns with event images and titles\";s:4:\"slug\";s:28:\"twentytwentyfive/event-3-col\";s:11:\"description\";s:95:\"A header with title and text and three columns that show 3 events with their images and titles.\";s:10:\"categories\";a:1:{i:0;s:6:\"banner\";}s:8:\"keywords\";a:3:{i:0;s:6:\"events\";i:1;s:7:\"columns\";i:2;s:6:\"images\";}}s:14:\"event-rsvp.php\";a:7:{s:5:\"title\";s:10:\"Event RSVP\";s:4:\"slug\";s:27:\"twentytwentyfive/event-rsvp\";s:11:\"description\";s:64:\"RSVP for an upcoming event with a cover image and event details.\";s:13:\"viewportWidth\";i:1400;s:10:\"categories\";a:1:{i:0;s:14:\"call-to-action\";}s:8:\"keywords\";a:3:{i:0;s:14:\"call-to-action\";i:1;s:4:\"rsvp\";i:2;s:5:\"event\";}s:10:\"blockTypes\";a:1:{i:0;s:17:\"core/post-content\";}}s:18:\"event-schedule.php\";a:5:{s:5:\"title\";s:14:\"Event schedule\";s:4:\"slug\";s:31:\"twentytwentyfive/event-schedule\";s:11:\"description\";s:54:\"A section with specified dates and times for an event.\";s:10:\"categories\";a:1:{i:0;s:5:\"about\";}s:8:\"keywords\";a:4:{i:0;s:6:\"events\";i:1;s:6:\"agenda\";i:2;s:8:\"schedule\";i:3;s:8:\"lectures\";}}s:19:\"footer-centered.php\";a:5:{s:5:\"title\";s:15:\"Centered footer\";s:4:\"slug\";s:32:\"twentytwentyfive/footer-centered\";s:11:\"description\";s:44:\"Footer with centered site title and tagline.\";s:10:\"categories\";a:1:{i:0;s:6:\"footer\";}s:10:\"blockTypes\";a:1:{i:0;s:25:\"core/template-part/footer\";}}s:18:\"footer-columns.php\";a:5:{s:5:\"title\";s:19:\"Footer with columns\";s:4:\"slug\";s:31:\"twentytwentyfive/footer-columns\";s:11:\"description\";s:45:\"Footer columns with title, tagline and links.\";s:10:\"categories\";a:1:{i:0;s:6:\"footer\";}s:10:\"blockTypes\";a:1:{i:0;s:25:\"core/template-part/footer\";}}s:21:\"footer-newsletter.php\";a:5:{s:5:\"title\";s:29:\"Footer with newsletter signup\";s:4:\"slug\";s:34:\"twentytwentyfive/footer-newsletter\";s:11:\"description\";s:51:\"Footer with large site title and newsletter signup.\";s:10:\"categories\";a:1:{i:0;s:6:\"footer\";}s:10:\"blockTypes\";a:1:{i:0;s:25:\"core/template-part/footer\";}}s:17:\"footer-social.php\";a:5:{s:5:\"title\";s:33:\"Centered footer with social links\";s:4:\"slug\";s:30:\"twentytwentyfive/footer-social\";s:11:\"description\";s:49:\"Footer with centered site title and social links.\";s:10:\"categories\";a:1:{i:0;s:6:\"footer\";}s:10:\"blockTypes\";a:1:{i:0;s:25:\"core/template-part/footer\";}}s:10:\"footer.php\";a:5:{s:5:\"title\";s:6:\"Footer\";s:4:\"slug\";s:23:\"twentytwentyfive/footer\";s:11:\"description\";s:51:\"Footer columns with logo, title, tagline and links.\";s:10:\"categories\";a:1:{i:0;s:6:\"footer\";}s:10:\"blockTypes\";a:1:{i:0;s:25:\"core/template-part/footer\";}}s:16:\"format-audio.php\";a:4:{s:5:\"title\";s:12:\"Audio format\";s:4:\"slug\";s:29:\"twentytwentyfive/format-audio\";s:11:\"description\";s:73:\"An audio post format with an image, title, audio player, and description.\";s:10:\"categories\";a:1:{i:0;s:28:\"twentytwentyfive_post-format\";}}s:15:\"format-link.php\";a:4:{s:5:\"title\";s:11:\"Link format\";s:4:\"slug\";s:28:\"twentytwentyfive/format-link\";s:11:\"description\";s:77:\"A link post format with a description and an emphasized link for key content.\";s:10:\"categories\";a:1:{i:0;s:28:\"twentytwentyfive_post-format\";}}s:15:\"grid-videos.php\";a:4:{s:5:\"title\";s:16:\"Grid with videos\";s:4:\"slug\";s:28:\"twentytwentyfive/grid-videos\";s:11:\"description\";s:19:\"A grid with videos.\";s:10:\"categories\";a:1:{i:0;s:5:\"about\";}}s:24:\"grid-with-categories.php\";a:5:{s:5:\"title\";s:20:\"Grid with categories\";s:4:\"slug\";s:37:\"twentytwentyfive/grid-with-categories\";s:11:\"description\";s:41:\"A grid section with different categories.\";s:13:\"viewportWidth\";i:1400;s:10:\"categories\";a:1:{i:0;s:6:\"banner\";}}s:19:\"header-centered.php\";a:5:{s:5:\"title\";s:20:\"Centered site header\";s:4:\"slug\";s:32:\"twentytwentyfive/header-centered\";s:11:\"description\";s:52:\"Site header with centered site title and navigation.\";s:10:\"categories\";a:1:{i:0;s:6:\"header\";}s:10:\"blockTypes\";a:1:{i:0;s:25:\"core/template-part/header\";}}s:18:\"header-columns.php\";a:5:{s:5:\"title\";s:19:\"Header with columns\";s:4:\"slug\";s:31:\"twentytwentyfive/header-columns\";s:11:\"description\";s:54:\"Site header with site title and navigation in columns.\";s:10:\"categories\";a:1:{i:0;s:6:\"header\";}s:10:\"blockTypes\";a:1:{i:0;s:25:\"core/template-part/header\";}}s:22:\"header-large-title.php\";a:5:{s:5:\"title\";s:23:\"Header with large title\";s:4:\"slug\";s:35:\"twentytwentyfive/header-large-title\";s:11:\"description\";s:63:\"Site header with large site title and right-aligned navigation.\";s:10:\"categories\";a:1:{i:0;s:6:\"header\";}s:10:\"blockTypes\";a:1:{i:0;s:25:\"core/template-part/header\";}}s:10:\"header.php\";a:5:{s:5:\"title\";s:6:\"Header\";s:4:\"slug\";s:23:\"twentytwentyfive/header\";s:11:\"description\";s:43:\"Site header with site title and navigation.\";s:10:\"categories\";a:1:{i:0;s:6:\"header\";}s:10:\"blockTypes\";a:1:{i:0;s:25:\"core/template-part/header\";}}s:36:\"heading-and-paragraph-with-image.php\";a:4:{s:5:\"title\";s:45:\"Heading and paragraph with image on the right\";s:4:\"slug\";s:49:\"twentytwentyfive/heading-and-paragraph-with-image\";s:11:\"description\";s:89:\"A two-column section with a heading and paragraph on the left, and an image on the right.\";s:10:\"categories\";a:1:{i:0;s:5:\"about\";}}s:13:\"hero-book.php\";a:5:{s:5:\"title\";s:9:\"Hero book\";s:4:\"slug\";s:26:\"twentytwentyfive/hero-book\";s:11:\"description\";s:66:\"A hero section for the book with a description and pre-order link.\";s:10:\"categories\";a:1:{i:0;s:6:\"banner\";}s:8:\"keywords\";a:3:{i:0;s:7:\"podcast\";i:1;s:4:\"hero\";i:2;s:7:\"stories\";}}s:25:\"hero-full-width-image.php\";a:4:{s:5:\"title\";s:22:\"Hero, full width image\";s:4:\"slug\";s:38:\"twentytwentyfive/hero-full-width-image\";s:11:\"description\";s:68:\"A hero with a full width image, heading, short paragraph and button.\";s:10:\"categories\";a:1:{i:0;s:6:\"banner\";}}s:41:\"hero-overlapped-book-cover-with-links.php\";a:4:{s:5:\"title\";s:38:\"Hero, overlapped book cover with links\";s:4:\"slug\";s:54:\"twentytwentyfive/hero-overlapped-book-cover-with-links\";s:11:\"description\";s:47:\"A hero with an overlapped book cover and links.\";s:10:\"categories\";a:1:{i:0;s:6:\"banner\";}}s:16:\"hero-podcast.php\";a:5:{s:5:\"title\";s:12:\"Hero podcast\";s:4:\"slug\";s:29:\"twentytwentyfive/hero-podcast\";s:11:\"description\";s:0:\"\";s:10:\"categories\";a:1:{i:0;s:6:\"banner\";}s:8:\"keywords\";a:3:{i:0;s:7:\"podcast\";i:1;s:4:\"hero\";i:2;s:7:\"stories\";}}s:14:\"hidden-404.php\";a:4:{s:5:\"title\";s:3:\"404\";s:4:\"slug\";s:27:\"twentytwentyfive/hidden-404\";s:11:\"description\";s:0:\"\";s:8:\"inserter\";b:0;}s:23:\"hidden-blog-heading.php\";a:4:{s:5:\"title\";s:19:\"Hidden blog heading\";s:4:\"slug\";s:36:\"twentytwentyfive/hidden-blog-heading\";s:11:\"description\";s:52:\"Hidden heading for the home page and index template.\";s:8:\"inserter\";b:0;}s:17:\"hidden-search.php\";a:4:{s:5:\"title\";s:6:\"Search\";s:4:\"slug\";s:30:\"twentytwentyfive/hidden-search\";s:11:\"description\";s:0:\"\";s:8:\"inserter\";b:0;}s:18:\"hidden-sidebar.php\";a:4:{s:5:\"title\";s:7:\"Sidebar\";s:4:\"slug\";s:31:\"twentytwentyfive/hidden-sidebar\";s:11:\"description\";s:0:\"\";s:8:\"inserter\";b:0;}s:21:\"hidden-written-by.php\";a:4:{s:5:\"title\";s:10:\"Written by\";s:4:\"slug\";s:34:\"twentytwentyfive/hidden-written-by\";s:11:\"description\";s:0:\"\";s:8:\"inserter\";b:0;}s:9:\"logos.php\";a:4:{s:5:\"title\";s:5:\"Logos\";s:4:\"slug\";s:22:\"twentytwentyfive/logos\";s:11:\"description\";s:77:\"Showcasing the podcast\'s clients with a heading and a series of client logos.\";s:10:\"categories\";a:1:{i:0;s:6:\"banner\";}}s:24:\"media-instagram-grid.php\";a:5:{s:5:\"title\";s:14:\"Instagram grid\";s:4:\"slug\";s:37:\"twentytwentyfive/media-instagram-grid\";s:11:\"description\";s:62:\"A grid section with photos and a link to an Instagram profile.\";s:13:\"viewportWidth\";i:1440;s:10:\"categories\";a:3:{i:0;s:5:\"media\";i:1;s:7:\"gallery\";i:2;s:8:\"featured\";}}s:14:\"more-posts.php\";a:5:{s:5:\"title\";s:10:\"More posts\";s:4:\"slug\";s:27:\"twentytwentyfive/more-posts\";s:11:\"description\";s:45:\"Displays a list of posts with title and date.\";s:10:\"categories\";a:1:{i:0;s:5:\"query\";}s:10:\"blockTypes\";a:1:{i:0;s:10:\"core/query\";}}s:21:\"overlapped-images.php\";a:4:{s:5:\"title\";s:41:\"Overlapping images and paragraph on right\";s:4:\"slug\";s:34:\"twentytwentyfive/overlapped-images\";s:11:\"description\";s:53:\"A section with overlapping images, and a description.\";s:10:\"categories\";a:2:{i:0;s:5:\"about\";i:1;s:8:\"featured\";}}s:22:\"page-business-home.php\";a:8:{s:5:\"title\";s:17:\"Business homepage\";s:4:\"slug\";s:35:\"twentytwentyfive/page-business-home\";s:11:\"description\";s:28:\"A business homepage pattern.\";s:13:\"viewportWidth\";i:1400;s:10:\"categories\";a:2:{i:0;s:21:\"twentytwentyfive_page\";i:1;s:8:\"featured\";}s:8:\"keywords\";a:1:{i:0;s:7:\"starter\";}s:10:\"blockTypes\";a:1:{i:0;s:17:\"core/post-content\";}s:9:\"postTypes\";a:2:{i:0;s:4:\"page\";i:1;s:11:\"wp_template\";}}s:20:\"page-coming-soon.php\";a:8:{s:5:\"title\";s:11:\"Coming soon\";s:4:\"slug\";s:33:\"twentytwentyfive/page-coming-soon\";s:11:\"description\";s:96:\"A full-width cover banner that can be applied to a page or it can work as a single landing page.\";s:13:\"viewportWidth\";i:1400;s:10:\"categories\";a:2:{i:0;s:21:\"twentytwentyfive_page\";i:1;s:8:\"featured\";}s:8:\"keywords\";a:1:{i:0;s:7:\"starter\";}s:10:\"blockTypes\";a:1:{i:0;s:17:\"core/post-content\";}s:9:\"postTypes\";a:2:{i:0;s:4:\"page\";i:1;s:11:\"wp_template\";}}s:15:\"page-cv-bio.php\";a:7:{s:5:\"title\";s:6:\"CV/bio\";s:4:\"slug\";s:28:\"twentytwentyfive/page-cv-bio\";s:11:\"description\";s:36:\"A pattern for a CV/Bio landing page.\";s:13:\"viewportWidth\";i:1400;s:10:\"categories\";a:3:{i:0;s:21:\"twentytwentyfive_page\";i:1;s:5:\"about\";i:2;s:8:\"featured\";}s:8:\"keywords\";a:1:{i:0;s:7:\"starter\";}s:10:\"blockTypes\";a:1:{i:0;s:17:\"core/post-content\";}}s:21:\"page-landing-book.php\";a:8:{s:5:\"title\";s:21:\"Landing page for book\";s:4:\"slug\";s:34:\"twentytwentyfive/page-landing-book\";s:11:\"description\";s:104:\"A landing page for the book with a hero section, pre-order links, locations, FAQs and newsletter signup.\";s:13:\"viewportWidth\";i:1400;s:10:\"categories\";a:2:{i:0;s:21:\"twentytwentyfive_page\";i:1;s:8:\"featured\";}s:8:\"keywords\";a:1:{i:0;s:7:\"starter\";}s:10:\"blockTypes\";a:1:{i:0;s:17:\"core/post-content\";}s:9:\"postTypes\";a:2:{i:0;s:4:\"page\";i:1;s:11:\"wp_template\";}}s:22:\"page-landing-event.php\";a:8:{s:5:\"title\";s:22:\"Landing page for event\";s:4:\"slug\";s:35:\"twentytwentyfive/page-landing-event\";s:11:\"description\";s:87:\"A landing page for the event with a hero section, description, FAQs and call to action.\";s:13:\"viewportWidth\";i:1400;s:10:\"categories\";a:2:{i:0;s:21:\"twentytwentyfive_page\";i:1;s:8:\"featured\";}s:8:\"keywords\";a:1:{i:0;s:7:\"starter\";}s:10:\"blockTypes\";a:1:{i:0;s:17:\"core/post-content\";}s:9:\"postTypes\";a:2:{i:0;s:4:\"page\";i:1;s:11:\"wp_template\";}}s:24:\"page-landing-podcast.php\";a:8:{s:5:\"title\";s:24:\"Landing page for podcast\";s:4:\"slug\";s:37:\"twentytwentyfive/page-landing-podcast\";s:11:\"description\";s:111:\"A landing page for the podcast with a hero section, description, logos, grid with videos and newsletter signup.\";s:13:\"viewportWidth\";i:1400;s:10:\"categories\";a:2:{i:0;s:21:\"twentytwentyfive_page\";i:1;s:8:\"featured\";}s:8:\"keywords\";a:1:{i:0;s:7:\"starter\";}s:10:\"blockTypes\";a:1:{i:0;s:17:\"core/post-content\";}s:9:\"postTypes\";a:2:{i:0;s:4:\"page\";i:1;s:11:\"wp_template\";}}s:50:\"page-link-in-bio-heading-paragraph-links-image.php\";a:7:{s:5:\"title\";s:59:\"Link in bio heading, paragraph, links and full-height image\";s:4:\"slug\";s:63:\"twentytwentyfive/page-link-in-bio-heading-paragraph-links-image\";s:11:\"description\";s:84:\"A link in bio landing page with a heading, paragraph, links and a full height image.\";s:13:\"viewportWidth\";i:1400;s:10:\"categories\";a:3:{i:0;s:21:\"twentytwentyfive_page\";i:1;s:6:\"banner\";i:2;s:8:\"featured\";}s:8:\"keywords\";a:1:{i:0;s:7:\"starter\";}s:10:\"blockTypes\";a:1:{i:0;s:17:\"core/post-content\";}}s:33:\"page-link-in-bio-wide-margins.php\";a:7:{s:5:\"title\";s:48:\"Link in bio with profile, links and wide margins\";s:4:\"slug\";s:46:\"twentytwentyfive/page-link-in-bio-wide-margins\";s:11:\"description\";s:86:\"A link in bio landing page with social links, a profile photo and a brief description.\";s:13:\"viewportWidth\";i:1400;s:10:\"categories\";a:3:{i:0;s:21:\"twentytwentyfive_page\";i:1;s:6:\"banner\";i:2;s:8:\"featured\";}s:8:\"keywords\";a:1:{i:0;s:7:\"starter\";}s:10:\"blockTypes\";a:1:{i:0;s:17:\"core/post-content\";}}s:39:\"page-link-in-bio-with-tight-margins.php\";a:8:{s:5:\"title\";s:30:\"Link in bio with tight margins\";s:4:\"slug\";s:52:\"twentytwentyfive/page-link-in-bio-with-tight-margins\";s:11:\"description\";s:90:\"A full-width, full-height link in bio section with an image, a paragraph and social links.\";s:13:\"viewportWidth\";i:1400;s:10:\"categories\";a:2:{i:0;s:21:\"twentytwentyfive_page\";i:1;s:6:\"banner\";}s:8:\"keywords\";a:1:{i:0;s:7:\"starter\";}s:10:\"blockTypes\";a:1:{i:0;s:17:\"core/post-content\";}s:9:\"postTypes\";a:2:{i:0;s:4:\"page\";i:1;s:11:\"wp_template\";}}s:23:\"page-portfolio-home.php\";a:8:{s:5:\"title\";s:18:\"Portfolio homepage\";s:4:\"slug\";s:36:\"twentytwentyfive/page-portfolio-home\";s:11:\"description\";s:29:\"A portfolio homepage pattern.\";s:13:\"viewportWidth\";i:1400;s:10:\"categories\";a:2:{i:0;s:21:\"twentytwentyfive_page\";i:1;s:5:\"posts\";}s:8:\"keywords\";a:1:{i:0;s:7:\"starter\";}s:10:\"blockTypes\";a:1:{i:0;s:17:\"core/post-content\";}s:9:\"postTypes\";a:2:{i:0;s:4:\"page\";i:1;s:11:\"wp_template\";}}s:18:\"page-shop-home.php\";a:8:{s:5:\"title\";s:13:\"Shop homepage\";s:4:\"slug\";s:31:\"twentytwentyfive/page-shop-home\";s:11:\"description\";s:24:\"A shop homepage pattern.\";s:13:\"viewportWidth\";i:1400;s:10:\"categories\";a:1:{i:0;s:21:\"twentytwentyfive_page\";}s:8:\"keywords\";a:1:{i:0;s:7:\"starter\";}s:10:\"blockTypes\";a:1:{i:0;s:17:\"core/post-content\";}s:9:\"postTypes\";a:2:{i:0;s:4:\"page\";i:1;s:11:\"wp_template\";}}s:19:\"post-navigation.php\";a:5:{s:5:\"title\";s:15:\"Post navigation\";s:4:\"slug\";s:32:\"twentytwentyfive/post-navigation\";s:11:\"description\";s:29:\"Next and previous post links.\";s:10:\"categories\";a:1:{i:0;s:4:\"text\";}s:10:\"blockTypes\";a:1:{i:0;s:25:\"core/post-navigation-link\";}}s:17:\"pricing-2-col.php\";a:5:{s:5:\"title\";s:18:\"Pricing, 2 columns\";s:4:\"slug\";s:30:\"twentytwentyfive/pricing-2-col\";s:11:\"description\";s:88:\"Pricing section with two columns, pricing plan, description, and call-to-action buttons.\";s:13:\"viewportWidth\";i:1400;s:10:\"categories\";a:1:{i:0;s:14:\"call-to-action\";}}s:17:\"pricing-3-col.php\";a:4:{s:5:\"title\";s:18:\"Pricing, 3 columns\";s:4:\"slug\";s:30:\"twentytwentyfive/pricing-3-col\";s:11:\"description\";s:100:\"A three-column boxed pricing table designed to showcase services, descriptions, and pricing options.\";s:10:\"categories\";a:3:{i:0;s:14:\"call-to-action\";i:1;s:6:\"banner\";i:2;s:8:\"services\";}}s:18:\"services-3-col.php\";a:4:{s:5:\"title\";s:19:\"Services, 3 columns\";s:4:\"slug\";s:31:\"twentytwentyfive/services-3-col\";s:11:\"description\";s:56:\"Three columns with images and text to showcase services.\";s:10:\"categories\";a:3:{i:0;s:14:\"call-to-action\";i:1;s:6:\"banner\";i:2;s:8:\"services\";}}s:36:\"services-subscriber-only-section.php\";a:4:{s:5:\"title\";s:33:\"Services, subscriber only section\";s:4:\"slug\";s:49:\"twentytwentyfive/services-subscriber-only-section\";s:11:\"description\";s:72:\"A subscriber-only section highlighting exclusive services and offerings.\";s:10:\"categories\";a:2:{i:0;s:14:\"call-to-action\";i:1;s:8:\"services\";}}s:24:\"services-team-photos.php\";a:4:{s:5:\"title\";s:21:\"Services, team photos\";s:4:\"slug\";s:37:\"twentytwentyfive/services-team-photos\";s:11:\"description\";s:59:\"Display team photos in a services section with grid layout.\";s:10:\"categories\";a:3:{i:0;s:6:\"banner\";i:1;s:14:\"call-to-action\";i:2;s:8:\"featured\";}}s:37:\"template-404-vertical-header-blog.php\";a:5:{s:5:\"title\";s:17:\"Right-aligned 404\";s:4:\"slug\";s:50:\"twentytwentyfive/template-404-vertical-header-blog\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";i:1400;s:13:\"templateTypes\";a:1:{i:0;s:3:\"404\";}}s:30:\"template-archive-news-blog.php\";a:6:{s:5:\"title\";s:17:\"News blog archive\";s:4:\"slug\";s:43:\"twentytwentyfive/template-archive-news-blog\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";i:1400;s:8:\"inserter\";b:0;s:13:\"templateTypes\";a:1:{i:0;s:7:\"archive\";}}s:31:\"template-archive-photo-blog.php\";a:6:{s:5:\"title\";s:18:\"Photo blog archive\";s:4:\"slug\";s:44:\"twentytwentyfive/template-archive-photo-blog\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";i:1400;s:8:\"inserter\";b:0;s:13:\"templateTypes\";a:1:{i:0;s:7:\"archive\";}}s:30:\"template-archive-text-blog.php\";a:6:{s:5:\"title\";s:17:\"Text blog archive\";s:4:\"slug\";s:43:\"twentytwentyfive/template-archive-text-blog\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";i:1400;s:8:\"inserter\";b:0;s:13:\"templateTypes\";a:1:{i:0;s:7:\"archive\";}}s:41:\"template-archive-vertical-header-blog.php\";a:6:{s:5:\"title\";s:21:\"Right-aligned archive\";s:4:\"slug\";s:54:\"twentytwentyfive/template-archive-vertical-header-blog\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";i:1400;s:8:\"inserter\";b:0;s:13:\"templateTypes\";a:1:{i:0;s:7:\"archive\";}}s:27:\"template-home-news-blog.php\";a:6:{s:5:\"title\";s:14:\"News blog home\";s:4:\"slug\";s:40:\"twentytwentyfive/template-home-news-blog\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";i:1400;s:8:\"inserter\";b:0;s:13:\"templateTypes\";a:3:{i:0;s:10:\"front-page\";i:1;s:5:\"index\";i:2;s:4:\"home\";}}s:28:\"template-home-photo-blog.php\";a:6:{s:5:\"title\";s:15:\"Photo blog home\";s:4:\"slug\";s:41:\"twentytwentyfive/template-home-photo-blog\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";i:1400;s:8:\"inserter\";b:0;s:13:\"templateTypes\";a:3:{i:0;s:10:\"front-page\";i:1;s:5:\"index\";i:2;s:4:\"home\";}}s:38:\"template-home-posts-grid-news-blog.php\";a:5:{s:5:\"title\";s:34:\"News blog with featured posts grid\";s:4:\"slug\";s:51:\"twentytwentyfive/template-home-posts-grid-news-blog\";s:11:\"description\";s:0:\"\";s:8:\"inserter\";b:0;s:13:\"templateTypes\";a:3:{i:0;s:10:\"front-page\";i:1;s:5:\"index\";i:2;s:4:\"home\";}}s:27:\"template-home-text-blog.php\";a:6:{s:5:\"title\";s:14:\"Text blog home\";s:4:\"slug\";s:40:\"twentytwentyfive/template-home-text-blog\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";i:1400;s:8:\"inserter\";b:0;s:13:\"templateTypes\";a:2:{i:0;s:10:\"front-page\";i:1;s:4:\"home\";}}s:38:\"template-home-vertical-header-blog.php\";a:6:{s:5:\"title\";s:18:\"Right-aligned home\";s:4:\"slug\";s:51:\"twentytwentyfive/template-home-vertical-header-blog\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";i:1400;s:8:\"inserter\";b:0;s:13:\"templateTypes\";a:3:{i:0;s:10:\"front-page\";i:1;s:5:\"index\";i:2;s:4:\"home\";}}s:40:\"template-home-with-sidebar-news-blog.php\";a:6:{s:5:\"title\";s:22:\"News blog with sidebar\";s:4:\"slug\";s:53:\"twentytwentyfive/template-home-with-sidebar-news-blog\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";i:1400;s:8:\"inserter\";b:0;s:13:\"templateTypes\";a:3:{i:0;s:10:\"front-page\";i:1;s:5:\"index\";i:2;s:4:\"home\";}}s:28:\"template-page-photo-blog.php\";a:5:{s:5:\"title\";s:15:\"Photo blog page\";s:4:\"slug\";s:41:\"twentytwentyfive/template-page-photo-blog\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";i:1400;s:13:\"templateTypes\";a:1:{i:0;s:4:\"page\";}}s:38:\"template-page-vertical-header-blog.php\";a:5:{s:5:\"title\";s:18:\"Right-aligned page\";s:4:\"slug\";s:51:\"twentytwentyfive/template-page-vertical-header-blog\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";i:1400;s:13:\"templateTypes\";a:1:{i:0;s:4:\"page\";}}s:33:\"template-query-loop-news-blog.php\";a:4:{s:5:\"title\";s:20:\"News blog query loop\";s:4:\"slug\";s:46:\"twentytwentyfive/template-query-loop-news-blog\";s:11:\"description\";s:0:\"\";s:8:\"inserter\";b:0;}s:34:\"template-query-loop-photo-blog.php\";a:6:{s:5:\"title\";s:16:\"Photo blog posts\";s:4:\"slug\";s:47:\"twentytwentyfive/template-query-loop-photo-blog\";s:11:\"description\";s:54:\"A list of posts, 3 columns, with only featured images.\";s:13:\"viewportWidth\";i:1400;s:10:\"categories\";a:1:{i:0;s:5:\"query\";}s:10:\"blockTypes\";a:1:{i:0;s:10:\"core/query\";}}s:33:\"template-query-loop-text-blog.php\";a:4:{s:5:\"title\";s:20:\"Text blog query loop\";s:4:\"slug\";s:46:\"twentytwentyfive/template-query-loop-text-blog\";s:11:\"description\";s:0:\"\";s:8:\"inserter\";b:0;}s:44:\"template-query-loop-vertical-header-blog.php\";a:4:{s:5:\"title\";s:24:\"Right-aligned query loop\";s:4:\"slug\";s:57:\"twentytwentyfive/template-query-loop-vertical-header-blog\";s:11:\"description\";s:0:\"\";s:8:\"inserter\";b:0;}s:23:\"template-query-loop.php\";a:5:{s:5:\"title\";s:23:\"List of posts, 1 column\";s:4:\"slug\";s:36:\"twentytwentyfive/template-query-loop\";s:11:\"description\";s:61:\"A list of posts, 1 column, with featured image and post date.\";s:10:\"categories\";a:1:{i:0;s:5:\"query\";}s:10:\"blockTypes\";a:1:{i:0;s:10:\"core/query\";}}s:29:\"template-search-news-blog.php\";a:6:{s:5:\"title\";s:24:\"News blog search results\";s:4:\"slug\";s:42:\"twentytwentyfive/template-search-news-blog\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";i:1400;s:8:\"inserter\";b:0;s:13:\"templateTypes\";a:1:{i:0;s:6:\"search\";}}s:30:\"template-search-photo-blog.php\";a:6:{s:5:\"title\";s:25:\"Photo blog search results\";s:4:\"slug\";s:43:\"twentytwentyfive/template-search-photo-blog\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";i:1400;s:8:\"inserter\";b:0;s:13:\"templateTypes\";a:1:{i:0;s:6:\"search\";}}s:29:\"template-search-text-blog.php\";a:6:{s:5:\"title\";s:24:\"Text blog search results\";s:4:\"slug\";s:42:\"twentytwentyfive/template-search-text-blog\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";i:1400;s:8:\"inserter\";b:0;s:13:\"templateTypes\";a:1:{i:0;s:6:\"search\";}}s:40:\"template-search-vertical-header-blog.php\";a:6:{s:5:\"title\";s:26:\"Right-aligned blog, search\";s:4:\"slug\";s:53:\"twentytwentyfive/template-search-vertical-header-blog\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";i:1400;s:8:\"inserter\";b:0;s:13:\"templateTypes\";a:1:{i:0;s:6:\"search\";}}s:40:\"template-single-left-aligned-content.php\";a:6:{s:5:\"title\";s:30:\"Post with left-aligned content\";s:4:\"slug\";s:47:\"twentytwentyfive/post-with-left-aligned-content\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";i:1400;s:8:\"inserter\";b:0;s:13:\"templateTypes\";a:2:{i:0;s:5:\"posts\";i:1;s:6:\"single\";}}s:29:\"template-single-news-blog.php\";a:6:{s:5:\"title\";s:34:\"News blog single post with sidebar\";s:4:\"slug\";s:42:\"twentytwentyfive/template-single-news-blog\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";i:1400;s:8:\"inserter\";b:0;s:13:\"templateTypes\";a:2:{i:0;s:5:\"posts\";i:1;s:6:\"single\";}}s:26:\"template-single-offset.php\";a:6:{s:5:\"title\";s:34:\"Offset post without featured image\";s:4:\"slug\";s:39:\"twentytwentyfive/template-single-offset\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";i:1400;s:8:\"inserter\";b:0;s:13:\"templateTypes\";a:2:{i:0;s:5:\"posts\";i:1;s:6:\"single\";}}s:30:\"template-single-photo-blog.php\";a:6:{s:5:\"title\";s:22:\"Photo blog single post\";s:4:\"slug\";s:43:\"twentytwentyfive/template-single-photo-blog\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";i:1400;s:8:\"inserter\";b:0;s:13:\"templateTypes\";a:2:{i:0;s:5:\"posts\";i:1;s:6:\"single\";}}s:29:\"template-single-text-blog.php\";a:6:{s:5:\"title\";s:21:\"Text blog single post\";s:4:\"slug\";s:42:\"twentytwentyfive/template-single-text-blog\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";i:1400;s:8:\"inserter\";b:0;s:13:\"templateTypes\";a:2:{i:0;s:5:\"posts\";i:1;s:6:\"single\";}}s:40:\"template-single-vertical-header-blog.php\";a:6:{s:5:\"title\";s:25:\"Right-aligned single post\";s:4:\"slug\";s:53:\"twentytwentyfive/template-single-vertical-header-blog\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";i:1400;s:8:\"inserter\";b:0;s:13:\"templateTypes\";a:2:{i:0;s:5:\"posts\";i:1;s:6:\"single\";}}s:22:\"testimonials-2-col.php\";a:5:{s:5:\"title\";s:21:\"2 columns with avatar\";s:4:\"slug\";s:35:\"twentytwentyfive/testimonials-2-col\";s:11:\"description\";s:42:\"Two columns with testimonials and avatars.\";s:10:\"categories\";a:1:{i:0;s:12:\"testimonials\";}s:8:\"keywords\";a:1:{i:0;s:11:\"testimonial\";}}s:22:\"testimonials-6-col.php\";a:5:{s:5:\"title\";s:35:\"3 column layout with 6 testimonials\";s:4:\"slug\";s:35:\"twentytwentyfive/testimonials-6-col\";s:11:\"description\";s:86:\"A section with three columns and two rows, each containing a testimonial and citation.\";s:10:\"categories\";a:1:{i:0;s:12:\"testimonials\";}s:8:\"keywords\";a:1:{i:0;s:11:\"testimonial\";}}s:22:\"testimonials-large.php\";a:5:{s:5:\"title\";s:32:\"Review with large image on right\";s:4:\"slug\";s:35:\"twentytwentyfive/testimonials-large\";s:11:\"description\";s:46:\"A testimonial with a large image on the right.\";s:10:\"categories\";a:1:{i:0;s:12:\"testimonials\";}s:8:\"keywords\";a:1:{i:0;s:11:\"testimonial\";}}s:13:\"text-faqs.php\";a:6:{s:5:\"title\";s:4:\"FAQs\";s:4:\"slug\";s:26:\"twentytwentyfive/text-faqs\";s:11:\"description\";s:68:\"A FAQs section with a FAQ heading and list of questions and answers.\";s:13:\"viewportWidth\";i:1400;s:10:\"categories\";a:2:{i:0;s:4:\"text\";i:1;s:5:\"about\";}s:8:\"keywords\";a:5:{i:0;s:3:\"faq\";i:1;s:5:\"about\";i:2;s:10:\"frequently\";i:3;s:5:\"asked\";i:4;s:9:\"questions\";}}s:19:\"vertical-header.php\";a:6:{s:5:\"title\";s:20:\"Vertical site header\";s:4:\"slug\";s:32:\"twentytwentyfive/vertical-header\";s:11:\"description\";s:52:\"Vertical site header with site title and navigation.\";s:13:\"viewportWidth\";i:300;s:10:\"categories\";a:1:{i:0;s:6:\"header\";}s:10:\"blockTypes\";a:1:{i:0;s:34:\"core/template-part/vertical-header\";}}}}','off'),(125,'_site_transient_update_core','O:8:\"stdClass\":3:{s:7:\"updates\";a:0:{}s:15:\"version_checked\";s:5:\"7.1.3\";s:12:\"last_checked\";i:1793053069;}','off'),(127,'_site_transient_timeout_theme_roots','1793054869','off'),(128,'_site_transient_theme_roots','a:3:{s:16:\"twentytwentyfive\";s:7:\"/themes\";s:16:\"twentytwentyfour\";s:7:\"/themes\";s:17:\"twentytwentythree\";s:7:\"/themes\";}','off'),(129,'_site_transient_update_themes','O:8:\"stdClass\":1:{s:12:\"last_checked\";i:1793053069;}','off'),(130,'action_scheduler_hybrid_store_demarkation','4','auto'),(131,'schema-ActionScheduler_StoreSchema','8.0.1793053069','auto'),(132,'schema-ActionScheduler_LoggerSchema','3.0.1793053069','auto'),(138,'woocommerce_newly_installed','yes','auto'),(139,'woocommerce_order_stats_has_fulfillment_column','no','off'),(140,'woocommerce_schema_version','920','auto'),(141,'woocommerce_store_address','','on'),(142,'woocommerce_store_address_2','','on'),(143,'woocommerce_store_city','','on'),(144,'woocommerce_default_country','AU:QLD','on'),(145,'woocommerce_store_postcode','','on'),(146,'woocommerce_allowed_countries','all','on'),(147,'woocommerce_all_except_countries','','on'),(148,'woocommerce_specific_allowed_countries','a:0:{}','on'),(149,'woocommerce_ship_to_countries','','on'),(150,'woocommerce_specific_ship_to_countries','','on'),(151,'woocommerce_default_customer_address','base','on'),(152,'woocommerce_address_autocomplete_enabled','no','on'),(153,'woocommerce_calc_taxes','yes','on'),(154,'woocommerce_enable_coupons','yes','on'),(155,'woocommerce_calc_discounts_sequentially','no','off'),(156,'woocommerce_currency','AUD','on'),(157,'woocommerce_currency_pos','left','on'),(158,'woocommerce_price_thousand_sep',',','on'),(159,'woocommerce_price_decimal_sep','.','on'),(160,'woocommerce_price_num_decimals','2','on'),(161,'woocommerce_shop_page_id','5','on'),(162,'woocommerce_cart_redirect_after_add','no','on'),(163,'woocommerce_enable_ajax_add_to_cart','yes','on'),(164,'woocommerce_placeholder_image','4','on'),(165,'woocommerce_weight_unit','lbs','on'),(166,'woocommerce_dimension_unit','in','on'),(167,'woocommerce_enable_reviews','yes','on'),(168,'woocommerce_review_rating_verification_label','yes','off'),(169,'woocommerce_review_rating_verification_required','no','off'),(170,'woocommerce_enable_review_rating','yes','on'),(171,'woocommerce_review_rating_required','yes','off'),(172,'woocommerce_manage_stock','yes','on'),(173,'woocommerce_hold_stock_minutes','60','off'),(174,'woocommerce_notify_low_stock','yes','off'),(175,'woocommerce_notify_no_stock','yes','off'),(176,'woocommerce_notify_backorder','yes','off'),(177,'woocommerce_stock_email_recipient','admin@example.test','off'),(178,'woocommerce_notify_low_stock_amount','2','off'),(179,'woocommerce_notify_no_stock_amount','0','on'),(180,'woocommerce_hide_out_of_stock_items','no','on'),(181,'woocommerce_stock_format','','on'),(182,'woocommerce_file_download_method','force','off'),(183,'woocommerce_downloads_redirect_fallback_allowed','no','off'),(184,'woocommerce_downloads_require_login','no','off'),(185,'woocommerce_downloads_grant_access_after_payment','yes','off'),(186,'woocommerce_downloads_deliver_inline','','off'),(187,'woocommerce_downloads_add_hash_to_filename','yes','on'),(188,'woocommerce_downloads_count_partial','yes','on'),(190,'woocommerce_attribute_lookup_direct_updates','no','on'),(191,'woocommerce_attribute_lookup_optimized_updates','no','on'),(192,'woocommerce_product_match_featured_image_by_sku','no','on'),(193,'woocommerce_prices_include_tax','no','on'),(194,'woocommerce_tax_based_on','shipping','on'),(195,'woocommerce_shipping_tax_class','inherit','on'),(196,'woocommerce_tax_round_at_subtotal','no','on'),(197,'woocommerce_tax_classes','','on'),(198,'woocommerce_tax_display_shop','excl','on'),(199,'woocommerce_tax_display_cart','excl','on'),(200,'woocommerce_price_display_suffix','','on'),(201,'woocommerce_tax_total_display','itemized','off'),(202,'woocommerce_enable_shipping_calc','yes','off'),(203,'woocommerce_shipping_cost_requires_address','no','on'),(204,'woocommerce_shipping_hide_rates_when_free','no','off'),(205,'woocommerce_ship_to_destination','billing','off'),(206,'woocommerce_shipping_debug_mode','no','on'),(207,'woocommerce_enable_guest_checkout','yes','off'),(208,'woocommerce_enable_checkout_login_reminder','no','off'),(209,'woocommerce_enable_delayed_account_creation','no','off'),(210,'woocommerce_enable_signup_and_login_from_checkout','no','off'),(211,'woocommerce_enable_myaccount_registration','no','off'),(212,'woocommerce_registration_generate_password','yes','off'),(213,'woocommerce_registration_generate_username','yes','off'),(214,'woocommerce_erasure_request_removes_order_data','no','off'),(215,'woocommerce_erasure_request_removes_download_data','no','off'),(216,'woocommerce_allow_bulk_remove_personal_data','no','off'),(217,'woocommerce_registration_privacy_policy_text','Your personal data will be used to support your experience throughout this website, to manage access to your account, and for other purposes described in our [privacy_policy].','on'),(218,'woocommerce_checkout_privacy_policy_text','Your personal data will be used to process your order, support your experience throughout this website, and for other purposes described in our [privacy_policy].','on'),(219,'woocommerce_delete_inactive_accounts','a:2:{s:6:\"number\";s:0:\"\";s:4:\"unit\";s:6:\"months\";}','off'),(220,'woocommerce_trash_pending_orders','','off'),(221,'woocommerce_trash_failed_orders','','off'),(222,'woocommerce_trash_cancelled_orders','','off'),(223,'woocommerce_anonymize_refunded_orders','a:2:{s:6:\"number\";s:0:\"\";s:4:\"unit\";s:6:\"months\";}','off'),(224,'woocommerce_anonymize_completed_orders','a:2:{s:6:\"number\";s:0:\"\";s:4:\"unit\";s:6:\"months\";}','off'),(225,'woocommerce_email_from_address','admin@example.test','off'),(226,'woocommerce_email_reply_to_enabled','no','off'),(227,'woocommerce_email_reply_to_name','','off'),(228,'woocommerce_email_reply_to_address','','off'),(229,'woocommerce_email_header_image','','off'),(230,'woocommerce_email_header_image_width','120','on'),(231,'woocommerce_email_header_alignment','left','on'),(232,'woocommerce_email_font_family','Helvetica','on'),(233,'woocommerce_email_footer_text','{site_title}<br />{store_address}','off'),(234,'woocommerce_email_base_color','#720eec','off'),(235,'woocommerce_email_background_color','#f7f7f7','off'),(236,'woocommerce_email_body_background_color','#ffffff','off'),(237,'woocommerce_email_text_color','#3c3c3c','off'),(238,'woocommerce_email_footer_text_color','#3c3c3c','off'),(239,'woocommerce_email_auto_sync_with_theme','no','off'),(240,'woocommerce_pos_store_address','','on'),(241,'woocommerce_pos_store_phone','','on'),(242,'woocommerce_pos_store_email','admin@example.test','on'),(243,'woocommerce_pos_refund_returns_policy','','on'),(244,'woocommerce_cart_page_id','6','off'),(245,'woocommerce_checkout_page_id','7','off'),(246,'woocommerce_myaccount_page_id','8','off'),(247,'woocommerce_terms_page_id','','off'),(248,'woocommerce_checkout_pay_endpoint','order-pay','on'),(249,'woocommerce_checkout_order_received_endpoint','order-received','on'),(250,'woocommerce_myaccount_add_payment_method_endpoint','add-payment-method','on'),(251,'woocommerce_myaccount_delete_payment_method_endpoint','delete-payment-method','on'),(252,'woocommerce_myaccount_set_default_payment_method_endpoint','set-default-payment-method','on'),(253,'woocommerce_myaccount_orders_endpoint','orders','on'),(254,'woocommerce_myaccount_view_order_endpoint','view-order','on'),(255,'woocommerce_myaccount_downloads_endpoint','downloads','on'),(256,'woocommerce_myaccount_edit_account_endpoint','edit-account','on'),(257,'woocommerce_myaccount_edit_address_endpoint','edit-address','on'),(258,'woocommerce_myaccount_payment_methods_endpoint','payment-methods','on'),(259,'woocommerce_myaccount_lost_password_endpoint','lost-password','on'),(260,'woocommerce_logout_endpoint','customer-logout','on'),(261,'woocommerce_allow_tracking','no','on'),(262,'woocommerce_show_marketplace_suggestions','yes','off'),(263,'woocommerce_custom_orders_table_enabled','no','on'),(264,'woocommerce_analytics_enabled','yes','on'),(265,'woocommerce_feature_rate_limit_checkout_enabled','no','on'),(266,'woocommerce_feature_order_withdrawal_enabled','no','on'),(267,'woocommerce_queue_flush_rewrite_rules','no','auto'),(268,'woocommerce_feature_order_attribution_enabled','yes','on'),(269,'woocommerce_hpos_datastore_caching_enabled','no','on'),(270,'woocommerce_feature_remote_logging_enabled','yes','on'),(271,'woocommerce_feature_deferred_transactional_emails_enabled','no','on'),(272,'woocommerce_feature_customer_review_request_enabled','no','on'),(273,'woocommerce_feature_email_improvements_enabled','no','on'),(276,'woocommerce_email_improvements_disabled_count','1','auto'),(277,'woocommerce_email_improvements_first_disabled_at','2026-10-26 22:17:51','auto'),(278,'woocommerce_email_improvements_last_disabled_at','2026-10-26 22:17:51','auto'),(279,'woocommerce_feature_blueprint_enabled','yes','on'),(280,'woocommerce_feature_cost_of_goods_sold_enabled','no','on'),(281,'woocommerce_feature_product_gallery_videos_enabled','no','on'),(282,'woocommerce_hpos_fts_index_enabled','no','on'),(283,'woocommerce_feature_block_email_editor_enabled','no','on'),(284,'woocommerce_feature_wc_visual_attribute_enabled','no','on'),(285,'woocommerce_feature_mcp_integration_enabled','no','on'),(286,'woocommerce_feature_destroy-empty-sessions_enabled','no','on'),(287,'woocommerce_feature_rest_api_caching_enabled','no','on'),(288,'woocommerce_cart_save_for_later_enabled','no','on'),(289,'woocommerce_product_wishlist_enabled','no','on'),(290,'woocommerce_feature_product_instance_caching_enabled','no','on'),(291,'woocommerce_feature_customer_stock_notifications_enabled','no','on'),(292,'woocommerce_feature_block_editor_unified_assets_enabled','no','on'),(293,'woocommerce_single_image_width','600','on'),(294,'woocommerce_thumbnail_image_width','300','on'),(295,'woocommerce_checkout_highlight_required_fields','yes','on'),(296,'woocommerce_demo_store','no','off'),(297,'wc_downloads_approved_directories_mode','enabled','auto'),(298,'woocommerce_permalinks','a:5:{s:12:\"product_base\";s:7:\"product\";s:13:\"category_base\";s:16:\"product-category\";s:8:\"tag_base\";s:11:\"product-tag\";s:14:\"attribute_base\";s:0:\"\";s:22:\"use_verbose_page_rules\";b:0;}','auto'),(302,'product_cat_children','a:0:{}','auto'),(303,'default_product_cat','15','auto'),(304,'woocommerce_refund_returns_page_id','9','auto'),(307,'woocommerce_paypal_settings','a:25:{s:7:\"enabled\";s:2:\"no\";s:5:\"title\";s:6:\"PayPal\";s:11:\"description\";s:85:\"Pay via PayPal; you can pay with your credit card if you don\'t have a PayPal account.\";s:5:\"email\";s:18:\"admin@example.test\";s:8:\"advanced\";s:0:\"\";s:8:\"testmode\";s:2:\"no\";s:13:\"paymentaction\";s:4:\"sale\";s:14:\"paypal_buttons\";s:3:\"yes\";s:14:\"invoice_prefix\";s:3:\"WC-\";s:13:\"send_shipping\";s:3:\"yes\";s:16:\"address_override\";s:2:\"no\";s:5:\"debug\";s:2:\"no\";s:9:\"image_url\";s:0:\"\";s:16:\"ipn_notification\";s:3:\"yes\";s:14:\"receiver_email\";s:18:\"admin@example.test\";s:14:\"identity_token\";s:0:\"\";s:11:\"api_details\";s:0:\"\";s:12:\"api_username\";s:0:\"\";s:12:\"api_password\";s:0:\"\";s:13:\"api_signature\";s:0:\"\";s:20:\"sandbox_api_username\";s:0:\"\";s:20:\"sandbox_api_password\";s:0:\"\";s:21:\"sandbox_api_signature\";s:0:\"\";s:28:\"transact_onboarding_complete\";s:2:\"no\";s:12:\"_should_load\";s:2:\"no\";}','on'),(308,'woocommerce_version','11.2.1','auto'),(309,'woocommerce_db_version','11.2.1','auto'),(310,'woocommerce_store_id','d51fedd6-3f7f-40ca-a932-3de279ad2246','auto'),(311,'woocommerce_admin_install_timestamp','1793053072','auto'),(312,'woocommerce_inbox_variant_assignment','5','auto'),(313,'woocommerce_remote_variant_assignment','90','auto'),(314,'woocommerce_attribute_lookup_enabled','no','auto'),(317,'woocommerce_admin_notices','a:0:{}','auto'),(318,'woocommerce_maxmind_geolocation_settings','a:1:{s:15:\"database_prefix\";s:32:\"r5CzKe7TG5UI6jsqXgUkqvK2NdMtL3Ks\";}','on'),(320,'widget_woocommerce_widget_cart','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(321,'widget_woocommerce_layered_nav_filters','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(322,'widget_woocommerce_layered_nav','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(323,'widget_woocommerce_price_filter','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(324,'widget_woocommerce_product_categories','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(325,'widget_woocommerce_product_search','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(326,'widget_woocommerce_product_tag_cloud','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(327,'widget_woocommerce_products','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(328,'widget_woocommerce_recently_viewed_products','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(329,'widget_woocommerce_top_rated_products','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(330,'widget_woocommerce_recent_reviews','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(331,'widget_woocommerce_rating_filter','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(332,'widget_wc_brands_brand_description','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(333,'widget_woocommerce_brand_nav','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(334,'widget_wc_brands_brand_thumbnails','a:1:{s:12:\"_multiwidget\";i:1;}','auto'),(336,'_site_transient_timeout_woocommerce_blocks_patterns','1795645074','off'),(337,'_site_transient_woocommerce_blocks_patterns','a:2:{s:7:\"version\";s:6:\"11.2.1\";s:8:\"patterns\";a:21:{i:0;a:10:{s:5:\"title\";s:23:\"Coming Soon Entire Site\";s:4:\"slug\";s:35:\"woocommerce/coming-soon-entire-site\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";s:0:\"\";s:10:\"categories\";s:11:\"WooCommerce\";s:8:\"keywords\";s:0:\"\";s:10:\"blockTypes\";s:0:\"\";s:8:\"inserter\";s:5:\"false\";s:13:\"templateTypes\";s:0:\"\";s:6:\"source\";s:27:\"coming-soon-entire-site.php\";}i:1;a:10:{s:5:\"title\";s:22:\"Coming Soon Store Only\";s:4:\"slug\";s:34:\"woocommerce/coming-soon-store-only\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";s:0:\"\";s:10:\"categories\";s:11:\"WooCommerce\";s:8:\"keywords\";s:0:\"\";s:10:\"blockTypes\";s:0:\"\";s:8:\"inserter\";s:5:\"false\";s:13:\"templateTypes\";s:0:\"\";s:6:\"source\";s:26:\"coming-soon-store-only.php\";}i:2;a:10:{s:5:\"title\";s:11:\"Coming Soon\";s:4:\"slug\";s:23:\"woocommerce/coming-soon\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";s:0:\"\";s:10:\"categories\";s:11:\"WooCommerce\";s:8:\"keywords\";s:0:\"\";s:10:\"blockTypes\";s:0:\"\";s:8:\"inserter\";s:5:\"false\";s:13:\"templateTypes\";s:0:\"\";s:6:\"source\";s:15:\"coming-soon.php\";}i:3;a:10:{s:5:\"title\";s:12:\"Large Footer\";s:4:\"slug\";s:31:\"woocommerce-blocks/footer-large\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";s:0:\"\";s:10:\"categories\";s:11:\"WooCommerce\";s:8:\"keywords\";s:0:\"\";s:10:\"blockTypes\";s:25:\"core/template-part/footer\";s:8:\"inserter\";s:0:\"\";s:13:\"templateTypes\";s:0:\"\";s:6:\"source\";s:16:\"footer-large.php\";}i:4;a:10:{s:5:\"title\";s:23:\"Footer with Simple Menu\";s:4:\"slug\";s:37:\"woocommerce-blocks/footer-simple-menu\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";s:0:\"\";s:10:\"categories\";s:11:\"WooCommerce\";s:8:\"keywords\";s:0:\"\";s:10:\"blockTypes\";s:25:\"core/template-part/footer\";s:8:\"inserter\";s:0:\"\";s:13:\"templateTypes\";s:0:\"\";s:6:\"source\";s:22:\"footer-simple-menu.php\";}i:5;a:10:{s:5:\"title\";s:19:\"Footer with 3 Menus\";s:4:\"slug\";s:38:\"woocommerce-blocks/footer-with-3-menus\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";s:0:\"\";s:10:\"categories\";s:11:\"WooCommerce\";s:8:\"keywords\";s:0:\"\";s:10:\"blockTypes\";s:25:\"core/template-part/footer\";s:8:\"inserter\";s:0:\"\";s:13:\"templateTypes\";s:0:\"\";s:6:\"source\";s:23:\"footer-with-3-menus.php\";}i:6;a:10:{s:5:\"title\";s:20:\"Centered Header Menu\";s:4:\"slug\";s:39:\"woocommerce-blocks/header-centered-menu\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";s:0:\"\";s:10:\"categories\";s:11:\"WooCommerce\";s:8:\"keywords\";s:0:\"\";s:10:\"blockTypes\";s:25:\"core/template-part/header\";s:8:\"inserter\";s:0:\"\";s:13:\"templateTypes\";s:0:\"\";s:6:\"source\";s:27:\"header-centered-pattern.php\";}i:7;a:10:{s:5:\"title\";s:23:\"Distraction Free Header\";s:4:\"slug\";s:42:\"woocommerce-blocks/header-distraction-free\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";s:0:\"\";s:10:\"categories\";s:11:\"WooCommerce\";s:8:\"keywords\";s:0:\"\";s:10:\"blockTypes\";s:25:\"core/template-part/header\";s:8:\"inserter\";s:0:\"\";s:13:\"templateTypes\";s:0:\"\";s:6:\"source\";s:27:\"header-distraction-free.php\";}i:8;a:10:{s:5:\"title\";s:16:\"Essential Header\";s:4:\"slug\";s:35:\"woocommerce-blocks/header-essential\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";s:0:\"\";s:10:\"categories\";s:11:\"WooCommerce\";s:8:\"keywords\";s:0:\"\";s:10:\"blockTypes\";s:25:\"core/template-part/header\";s:8:\"inserter\";s:0:\"\";s:13:\"templateTypes\";s:0:\"\";s:6:\"source\";s:20:\"header-essential.php\";}i:9;a:10:{s:5:\"title\";s:12:\"Large Header\";s:4:\"slug\";s:31:\"woocommerce-blocks/header-large\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";s:0:\"\";s:10:\"categories\";s:11:\"WooCommerce\";s:8:\"keywords\";s:0:\"\";s:10:\"blockTypes\";s:25:\"core/template-part/header\";s:8:\"inserter\";s:0:\"\";s:13:\"templateTypes\";s:0:\"\";s:6:\"source\";s:16:\"header-large.php\";}i:10;a:10:{s:5:\"title\";s:14:\"Minimal Header\";s:4:\"slug\";s:33:\"woocommerce-blocks/header-minimal\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";s:0:\"\";s:10:\"categories\";s:11:\"WooCommerce\";s:8:\"keywords\";s:0:\"\";s:10:\"blockTypes\";s:25:\"core/template-part/header\";s:8:\"inserter\";s:0:\"\";s:13:\"templateTypes\";s:0:\"\";s:6:\"source\";s:18:\"header-minimal.php\";}i:11;a:10:{s:5:\"title\";s:33:\"No Products Found - Clear Filters\";s:4:\"slug\";s:43:\"woocommerce/no-products-found-clear-filters\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";s:0:\"\";s:10:\"categories\";s:11:\"WooCommerce\";s:8:\"keywords\";s:0:\"\";s:10:\"blockTypes\";s:0:\"\";s:8:\"inserter\";s:2:\"no\";s:13:\"templateTypes\";s:0:\"\";s:6:\"source\";s:29:\"no-products-found-filters.php\";}i:12;a:10:{s:5:\"title\";s:17:\"No Products Found\";s:4:\"slug\";s:29:\"woocommerce/no-products-found\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";s:0:\"\";s:10:\"categories\";s:11:\"WooCommerce\";s:8:\"keywords\";s:0:\"\";s:10:\"blockTypes\";s:0:\"\";s:8:\"inserter\";s:2:\"no\";s:13:\"templateTypes\";s:0:\"\";s:6:\"source\";s:21:\"no-products-found.php\";}i:13;a:10:{s:5:\"title\";s:19:\"Default Coming Soon\";s:4:\"slug\";s:36:\"woocommerce/page-coming-soon-default\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";s:0:\"\";s:10:\"categories\";s:11:\"WooCommerce\";s:8:\"keywords\";s:0:\"\";s:10:\"blockTypes\";s:0:\"\";s:8:\"inserter\";s:5:\"false\";s:13:\"templateTypes\";s:11:\"coming-soon\";s:6:\"source\";s:28:\"page-coming-soon-default.php\";}i:14;a:10:{s:5:\"title\";s:25:\"Coming Soon Image Gallery\";s:4:\"slug\";s:42:\"woocommerce/page-coming-soon-image-gallery\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";s:0:\"\";s:10:\"categories\";s:11:\"WooCommerce\";s:8:\"keywords\";s:0:\"\";s:10:\"blockTypes\";s:0:\"\";s:8:\"inserter\";s:5:\"false\";s:13:\"templateTypes\";s:11:\"coming-soon\";s:6:\"source\";s:34:\"page-coming-soon-image-gallery.php\";}i:15;a:10:{s:5:\"title\";s:30:\"Coming Soon Minimal Left Image\";s:4:\"slug\";s:47:\"woocommerce/page-coming-soon-minimal-left-image\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";s:0:\"\";s:10:\"categories\";s:11:\"WooCommerce\";s:8:\"keywords\";s:0:\"\";s:10:\"blockTypes\";s:0:\"\";s:8:\"inserter\";s:5:\"false\";s:13:\"templateTypes\";s:11:\"coming-soon\";s:6:\"source\";s:39:\"page-coming-soon-minimal-left-image.php\";}i:16;a:10:{s:5:\"title\";s:24:\"Coming Soon Modern Black\";s:4:\"slug\";s:41:\"woocommerce/page-coming-soon-modern-black\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";s:0:\"\";s:10:\"categories\";s:11:\"WooCommerce\";s:8:\"keywords\";s:0:\"\";s:10:\"blockTypes\";s:0:\"\";s:8:\"inserter\";s:5:\"false\";s:13:\"templateTypes\";s:11:\"coming-soon\";s:6:\"source\";s:33:\"page-coming-soon-modern-black.php\";}i:17;a:10:{s:5:\"title\";s:29:\"Coming Soon Split Right Image\";s:4:\"slug\";s:46:\"woocommerce/page-coming-soon-split-right-image\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";s:0:\"\";s:10:\"categories\";s:11:\"WooCommerce\";s:8:\"keywords\";s:0:\"\";s:10:\"blockTypes\";s:0:\"\";s:8:\"inserter\";s:5:\"false\";s:13:\"templateTypes\";s:11:\"coming-soon\";s:6:\"source\";s:38:\"page-coming-soon-split-right-image.php\";}i:18;a:10:{s:5:\"title\";s:34:\"Coming Soon with Header and Footer\";s:4:\"slug\";s:47:\"woocommerce/page-coming-soon-with-header-footer\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";s:0:\"\";s:10:\"categories\";s:11:\"WooCommerce\";s:8:\"keywords\";s:0:\"\";s:10:\"blockTypes\";s:0:\"\";s:8:\"inserter\";s:5:\"false\";s:13:\"templateTypes\";s:11:\"coming-soon\";s:6:\"source\";s:39:\"page-coming-soon-with-header-footer.php\";}i:19;a:10:{s:5:\"title\";s:14:\"Product Search\";s:4:\"slug\";s:31:\"woocommerce/product-search-form\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";s:0:\"\";s:10:\"categories\";s:11:\"WooCommerce\";s:8:\"keywords\";s:0:\"\";s:10:\"blockTypes\";s:0:\"\";s:8:\"inserter\";s:2:\"no\";s:13:\"templateTypes\";s:0:\"\";s:6:\"source\";s:23:\"product-search-form.php\";}i:20;a:10:{s:5:\"title\";s:16:\"Related Products\";s:4:\"slug\";s:35:\"woocommerce-blocks/related-products\";s:11:\"description\";s:0:\"\";s:13:\"viewportWidth\";s:0:\"\";s:10:\"categories\";s:11:\"WooCommerce\";s:8:\"keywords\";s:0:\"\";s:10:\"blockTypes\";s:0:\"\";s:8:\"inserter\";s:5:\"false\";s:13:\"templateTypes\";s:0:\"\";s:6:\"source\";s:20:\"related-products.php\";}}}','off'),(338,'woocommerce_checkout_phone_field','optional','auto'),(339,'woocommerce_checkout_company_field','hidden','auto'),(340,'woocommerce_checkout_address_2_field','optional','auto'),(343,'woocommerce_task_list_tracked_completed_actions','a:1:{i:0;s:3:\"tax\";}','auto'),(345,'woocommerce_flat_rate_1_settings','a:3:{s:5:\"title\";s:9:\"Flat rate\";s:10:\"tax_status\";s:7:\"taxable\";s:4:\"cost\";s:5:\"10.00\";}','auto'),(346,'woocommerce_free_shipping_2_settings','a:4:{s:5:\"title\";s:13:\"Free shipping\";s:8:\"requires\";s:10:\"min_amount\";s:10:\"min_amount\";s:6:\"100.00\";s:16:\"ignore_discounts\";s:2:\"no\";}','auto'),(347,'woocommerce_flat_rate_3_settings','a:3:{s:5:\"title\";s:9:\"Flat rate\";s:10:\"tax_status\";s:7:\"taxable\";s:4:\"cost\";s:5:\"15.00\";}','auto'),(348,'woocommerce_free_shipping_4_settings','a:2:{s:5:\"title\";s:13:\"Free shipping\";s:8:\"requires\";s:6:\"coupon\";}','auto'),(349,'woocommerce_flat_rate_5_settings','a:3:{s:5:\"title\";s:13:\"International\";s:10:\"tax_status\";s:4:\"none\";s:4:\"cost\";s:5:\"25.00\";}','auto'),(354,'woocommerce_task_list_tracked_completed_tasks','a:1:{i:0;s:8:\"products\";}','auto'),(384,'woocommerce_custom_orders_table_data_sync_enabled','no','auto'),(385,'woocommerce_custom_orders_table_created','yes','auto');
/*!40000 ALTER TABLE `wp_options` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_postmeta`
--

DROP TABLE IF EXISTS `wp_postmeta`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_postmeta` (
  `meta_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `post_id` bigint unsigned NOT NULL DEFAULT '0',
  `meta_key` varchar(255) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `meta_value` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci,
  PRIMARY KEY (`meta_id`),
  KEY `post_id` (`post_id`),
  KEY `meta_key` (`meta_key`(191))
) ENGINE=InnoDB AUTO_INCREMENT=807 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_postmeta`
--

LOCK TABLES `wp_postmeta` WRITE;
/*!40000 ALTER TABLE `wp_postmeta` DISABLE KEYS */;
INSERT INTO `wp_postmeta` VALUES (1,2,'_wp_page_template','default'),(2,3,'_wp_page_template','default'),(3,4,'_wp_attached_file','woocommerce-placeholder.webp'),(4,4,'_wp_attachment_metadata','a:6:{s:5:\"width\";i:1200;s:6:\"height\";i:1200;s:4:\"file\";s:28:\"woocommerce-placeholder.webp\";s:8:\"filesize\";i:9892;s:5:\"sizes\";a:4:{s:6:\"medium\";a:5:{s:4:\"file\";s:36:\"woocommerce-placeholder-300x300.webp\";s:5:\"width\";i:300;s:6:\"height\";i:300;s:9:\"mime-type\";s:10:\"image/webp\";s:8:\"filesize\";i:1362;}s:5:\"large\";a:5:{s:4:\"file\";s:38:\"woocommerce-placeholder-1024x1024.webp\";s:5:\"width\";i:1024;s:6:\"height\";i:1024;s:9:\"mime-type\";s:10:\"image/webp\";s:8:\"filesize\";i:6032;}s:9:\"thumbnail\";a:5:{s:4:\"file\";s:36:\"woocommerce-placeholder-150x150.webp\";s:5:\"width\";i:150;s:6:\"height\";i:150;s:9:\"mime-type\";s:10:\"image/webp\";s:8:\"filesize\";i:662;}s:12:\"medium_large\";a:5:{s:4:\"file\";s:36:\"woocommerce-placeholder-768x768.webp\";s:5:\"width\";i:768;s:6:\"height\";i:768;s:9:\"mime-type\";s:10:\"image/webp\";s:8:\"filesize\";i:4240;}}s:10:\"image_meta\";a:13:{s:8:\"aperture\";s:1:\"0\";s:6:\"credit\";s:0:\"\";s:6:\"camera\";s:0:\"\";s:7:\"caption\";s:0:\"\";s:17:\"created_timestamp\";s:1:\"0\";s:9:\"copyright\";s:0:\"\";s:12:\"focal_length\";s:1:\"0\";s:3:\"iso\";s:1:\"0\";s:13:\"shutter_speed\";s:1:\"0\";s:5:\"title\";s:0:\"\";s:11:\"orientation\";s:1:\"0\";s:8:\"keywords\";a:0:{}s:3:\"alt\";s:0:\"\";}}'),(5,10,'_sku','MUG'),(6,10,'_regular_price','19.95'),(7,10,'total_sales','6'),(8,10,'_tax_status','taxable'),(9,10,'_tax_class',''),(10,10,'_manage_stock','no'),(11,10,'_backorders','no'),(12,10,'_sold_individually','no'),(13,10,'_virtual','no'),(14,10,'_downloadable','no'),(15,10,'_download_limit','-1'),(16,10,'_download_expiry','-1'),(17,10,'_stock',NULL),(18,10,'_stock_status','instock'),(19,10,'_wc_average_rating','0'),(20,10,'_wc_review_count','0'),(21,10,'_product_version','11.2.1'),(22,10,'_price','19.95'),(23,11,'_sku','BOOK'),(24,11,'_regular_price','12.99'),(25,11,'total_sales','6'),(26,11,'_tax_status','taxable'),(27,11,'_tax_class','reduced-rate'),(28,11,'_manage_stock','no'),(29,11,'_backorders','no'),(30,11,'_sold_individually','no'),(31,11,'_virtual','no'),(32,11,'_downloadable','no'),(33,11,'_download_limit','-1'),(34,11,'_download_expiry','-1'),(35,11,'_stock',NULL),(36,11,'_stock_status','instock'),(37,11,'_wc_average_rating','0'),(38,11,'_wc_review_count','0'),(39,11,'_product_version','11.2.1'),(40,11,'_price','12.99'),(41,12,'_sku','POSTER'),(42,12,'_regular_price','7.33'),(43,12,'total_sales','2'),(44,12,'_tax_status','taxable'),(45,12,'_tax_class',''),(46,12,'_manage_stock','no'),(47,12,'_backorders','no'),(48,12,'_sold_individually','no'),(49,12,'_virtual','no'),(50,12,'_downloadable','no'),(51,12,'_download_limit','-1'),(52,12,'_download_expiry','-1'),(53,12,'_stock',NULL),(54,12,'_stock_status','instock'),(55,12,'_wc_average_rating','0'),(56,12,'_wc_review_count','0'),(57,12,'_product_version','11.2.1'),(58,12,'_price','7.33'),(59,13,'_sku','LAMP'),(60,13,'_regular_price','149.00'),(61,13,'total_sales','2'),(62,13,'_tax_status','taxable'),(63,13,'_tax_class',''),(64,13,'_manage_stock','no'),(65,13,'_backorders','no'),(66,13,'_sold_individually','no'),(67,13,'_virtual','no'),(68,13,'_downloadable','no'),(69,13,'_download_limit','-1'),(70,13,'_download_expiry','-1'),(71,13,'_stock',NULL),(72,13,'_stock_status','instock'),(73,13,'_wc_average_rating','0'),(74,13,'_wc_review_count','0'),(75,13,'_product_version','11.2.1'),(76,13,'_price','149.00'),(77,14,'_sku','GIFT'),(78,14,'_regular_price','50.00'),(79,14,'total_sales','3'),(80,14,'_tax_status','none'),(81,14,'_tax_class',''),(82,14,'_manage_stock','no'),(83,14,'_backorders','no'),(84,14,'_sold_individually','no'),(85,14,'_virtual','yes'),(86,14,'_downloadable','no'),(87,14,'_download_limit','-1'),(88,14,'_download_expiry','-1'),(89,14,'_stock',NULL),(90,14,'_stock_status','instock'),(91,14,'_wc_average_rating','0'),(92,14,'_wc_review_count','0'),(93,14,'_product_version','11.2.1'),(94,14,'_price','50.00'),(95,15,'_sku','TEE'),(96,15,'total_sales','8'),(97,15,'_tax_status','taxable'),(98,15,'_tax_class',''),(99,15,'_manage_stock','no'),(100,15,'_backorders','no'),(101,15,'_sold_individually','no'),(102,15,'_virtual','no'),(103,15,'_downloadable','no'),(104,15,'_download_limit','-1'),(105,15,'_download_expiry','-1'),(106,15,'_stock',NULL),(107,15,'_stock_status','instock'),(108,15,'_wc_average_rating','0'),(109,15,'_wc_review_count','0'),(110,15,'_product_attributes','a:1:{s:7:\"pa_size\";a:6:{s:4:\"name\";s:7:\"pa_size\";s:5:\"value\";s:0:\"\";s:8:\"position\";i:0;s:10:\"is_visible\";i:1;s:12:\"is_variation\";i:1;s:11:\"is_taxonomy\";i:1;}}'),(111,15,'_product_version','11.2.1'),(112,16,'_variation_description',''),(113,16,'_sku','TEE-S'),(114,16,'_regular_price','25.00'),(115,16,'total_sales','0'),(116,16,'_tax_status','taxable'),(117,16,'_tax_class','parent'),(118,16,'_manage_stock','no'),(119,16,'_backorders','no'),(120,16,'_sold_individually','no'),(121,16,'_virtual','no'),(122,16,'_downloadable','no'),(123,16,'_download_limit','-1'),(124,16,'_download_expiry','-1'),(125,16,'_stock',NULL),(126,16,'_stock_status','instock'),(127,16,'_wc_average_rating','0'),(128,16,'_wc_review_count','0'),(129,16,'attribute_pa_size','s'),(130,16,'_price','25.00'),(131,16,'_product_version','11.2.1'),(132,17,'_variation_description',''),(133,17,'_sku','TEE-M'),(134,17,'_regular_price','25.00'),(135,17,'_sale_price','22.00'),(136,17,'total_sales','0'),(137,17,'_tax_status','taxable'),(138,17,'_tax_class','parent'),(139,17,'_manage_stock','no'),(140,17,'_backorders','no'),(141,17,'_sold_individually','no'),(142,17,'_virtual','no'),(143,17,'_downloadable','no'),(144,17,'_download_limit','-1'),(145,17,'_download_expiry','-1'),(146,17,'_stock',NULL),(147,17,'_stock_status','instock'),(148,17,'_wc_average_rating','0'),(149,17,'_wc_review_count','0'),(150,17,'attribute_pa_size','m'),(151,17,'_price','22.00'),(152,17,'_product_version','11.2.1'),(153,18,'_variation_description',''),(154,18,'_sku','TEE-L'),(155,18,'_regular_price','27.50'),(156,18,'total_sales','0'),(157,18,'_tax_status','taxable'),(158,18,'_tax_class','parent'),(159,18,'_manage_stock','no'),(160,18,'_backorders','no'),(161,18,'_sold_individually','no'),(162,18,'_virtual','no'),(163,18,'_downloadable','no'),(164,18,'_download_limit','-1'),(165,18,'_download_expiry','-1'),(166,18,'_stock',NULL),(167,18,'_stock_status','instock'),(168,18,'_wc_average_rating','0'),(169,18,'_wc_review_count','0'),(170,18,'attribute_pa_size','l'),(171,18,'_price','27.50'),(172,18,'_product_version','11.2.1'),(176,19,'discount_type','percent'),(177,19,'coupon_amount','10'),(178,19,'individual_use','no'),(179,19,'usage_limit','0'),(180,19,'usage_limit_per_user','0'),(181,19,'limit_usage_to_x_items',NULL),(182,19,'usage_count','2'),(183,19,'date_expires',NULL),(184,19,'free_shipping','no'),(185,19,'exclude_sale_items','no'),(186,20,'discount_type','fixed_cart'),(187,20,'coupon_amount','5'),(188,20,'individual_use','no'),(189,20,'usage_limit','0'),(190,20,'usage_limit_per_user','0'),(191,20,'limit_usage_to_x_items',NULL),(192,20,'usage_count','2'),(193,20,'date_expires',NULL),(194,20,'free_shipping','no'),(195,20,'exclude_sale_items','no'),(196,21,'discount_type','fixed_product'),(197,21,'coupon_amount','2'),(198,21,'individual_use','no'),(199,21,'usage_limit','0'),(200,21,'usage_limit_per_user','0'),(201,21,'limit_usage_to_x_items',NULL),(202,21,'usage_count','1'),(203,21,'date_expires',NULL),(204,21,'free_shipping','no'),(205,21,'exclude_sale_items','no'),(206,22,'discount_type','percent'),(207,22,'coupon_amount','0'),(208,22,'individual_use','no'),(209,22,'usage_limit','0'),(210,22,'usage_limit_per_user','0'),(211,22,'limit_usage_to_x_items',NULL),(212,22,'usage_count','0'),(213,22,'date_expires',NULL),(214,22,'free_shipping','yes'),(215,22,'exclude_sale_items','no'),(216,23,'discount_type','percent'),(217,23,'coupon_amount','15'),(218,23,'individual_use','no'),(219,23,'usage_limit','0'),(220,23,'usage_limit_per_user','0'),(221,23,'limit_usage_to_x_items',NULL),(222,23,'usage_count','0'),(223,23,'date_expires',NULL),(224,23,'free_shipping','no'),(225,23,'exclude_sale_items','yes'),(226,24,'discount_type','percent'),(227,24,'coupon_amount','20'),(228,24,'individual_use','yes'),(229,24,'usage_limit','0'),(230,24,'usage_limit_per_user','0'),(231,24,'limit_usage_to_x_items',NULL),(232,24,'usage_count','1'),(233,24,'date_expires',NULL),(234,24,'free_shipping','no'),(235,24,'exclude_sale_items','no'),(236,15,'_price','22.00'),(237,15,'_price','25.00'),(238,15,'_price','27.50'),(239,25,'_order_key','wc_order_SZLocxUIjWiNT'),(240,25,'_customer_user','2'),(241,25,'_customer_ip_address','127.0.0.1'),(242,25,'_customer_user_agent','WP CLI 2.12.0'),(243,25,'_created_via','checkout'),(244,25,'_download_permissions_granted','yes'),(245,25,'_recorded_sales','yes'),(246,25,'_recorded_coupon_usage_counts','yes'),(247,25,'_new_order_email_sent','false'),(248,25,'_order_stock_reduced','yes'),(249,25,'_billing_email','ada@example.test'),(250,25,'_order_currency','AUD'),(251,25,'_cart_discount','0'),(252,25,'_cart_discount_tax','0'),(253,25,'_order_shipping','10'),(254,25,'_order_shipping_tax','1'),(255,25,'_order_tax','6.19'),(256,25,'_order_total','79.09'),(257,25,'_order_version','11.2.1'),(258,25,'_prices_include_tax','no'),(259,25,'_billing_address_index','         ada@example.test '),(260,25,'_shipping_address_index','         '),(261,25,'_billing_first_name','Ada'),(262,25,'_billing_last_name','Lovelace'),(263,25,'_billing_address_1','1 Harbour St'),(264,25,'_billing_city','Brisbane'),(265,25,'_billing_state','QLD'),(266,25,'_billing_postcode','4000'),(267,25,'_billing_country','AU'),(268,25,'_billing_phone','0400000000'),(269,25,'_shipping_first_name','Ada'),(270,25,'_shipping_last_name','Lovelace'),(271,25,'_shipping_address_1','1 Harbour St'),(272,25,'_shipping_city','Brisbane'),(273,25,'_shipping_state','QLD'),(274,25,'_shipping_postcode','4000'),(275,25,'_shipping_country','AU'),(276,25,'_shipping_email','ada@example.test'),(277,25,'_shipping_phone','0400000000'),(278,25,'_payment_method','bacs'),(279,25,'_payment_method_title','Direct bank transfer'),(280,25,'_transaction_id','fixture-1'),(281,25,'_date_completed','1793053106'),(282,25,'_date_paid','1788253200'),(283,25,'_paid_date','2026-09-01 09:00:00'),(284,25,'_completed_date','2026-10-26 22:18:26'),(285,26,'_order_key','wc_order_1wa7sJNyWh1Pg'),(286,26,'_customer_user','2'),(287,26,'_customer_ip_address','127.0.0.1'),(288,26,'_customer_user_agent','WP CLI 2.12.0'),(289,26,'_created_via','checkout'),(290,26,'_download_permissions_granted','yes'),(291,26,'_recorded_sales','yes'),(292,26,'_recorded_coupon_usage_counts','yes'),(293,26,'_new_order_email_sent','false'),(294,26,'_order_stock_reduced','yes'),(295,26,'_billing_email','ada@example.test'),(296,26,'_order_currency','AUD'),(297,26,'_cart_discount','14.9'),(298,26,'_cart_discount_tax','1.49'),(299,26,'_order_shipping','0'),(300,26,'_order_shipping_tax','0'),(301,26,'_order_tax','13.41'),(302,26,'_order_total','147.51'),(303,26,'_order_version','11.2.1'),(304,26,'_prices_include_tax','no'),(305,26,'_billing_address_index','         ada@example.test '),(306,26,'_shipping_address_index','         '),(307,26,'_billing_first_name','Ada'),(308,26,'_billing_last_name','Lovelace'),(309,26,'_billing_address_1','1 Harbour St'),(310,26,'_billing_city','Brisbane'),(311,26,'_billing_state','QLD'),(312,26,'_billing_postcode','4000'),(313,26,'_billing_country','AU'),(314,26,'_billing_phone','0400000000'),(315,26,'_shipping_first_name','Ada'),(316,26,'_shipping_last_name','Lovelace'),(317,26,'_shipping_address_1','1 Harbour St'),(318,26,'_shipping_city','Brisbane'),(319,26,'_shipping_state','QLD'),(320,26,'_shipping_postcode','4000'),(321,26,'_shipping_country','AU'),(322,26,'_shipping_email','ada@example.test'),(323,26,'_shipping_phone','0400000000'),(324,19,'_used_by','2'),(325,26,'_payment_method','bacs'),(326,26,'_payment_method_title','Direct bank transfer'),(327,26,'_transaction_id','fixture-2'),(328,26,'_date_completed','1793053107'),(329,26,'_date_paid','1788345000'),(330,26,'_paid_date','2026-09-02 10:30:00'),(331,26,'_completed_date','2026-10-26 22:18:27'),(332,27,'_order_key','wc_order_2jkklmsJU9vMZ'),(333,27,'_customer_user','3'),(334,27,'_customer_ip_address','127.0.0.1'),(335,27,'_customer_user_agent','WP CLI 2.12.0'),(336,27,'_created_via','checkout'),(337,27,'_download_permissions_granted','yes'),(338,27,'_recorded_sales','yes'),(339,27,'_recorded_coupon_usage_counts','yes'),(340,27,'_new_order_email_sent','false'),(341,27,'_order_stock_reduced','yes'),(342,27,'_billing_email','grace@example.test'),(343,27,'_order_currency','AUD'),(344,27,'_cart_discount','0'),(345,27,'_cart_discount_tax','0'),(346,27,'_order_shipping','15'),(347,27,'_order_shipping_tax','1.09'),(348,27,'_order_tax','2.58'),(349,27,'_order_total','72.30'),(350,27,'_order_version','11.2.1'),(351,27,'_prices_include_tax','no'),(352,27,'_billing_address_index','         grace@example.test '),(353,27,'_shipping_address_index','         '),(354,27,'_billing_first_name','Grace'),(355,27,'_billing_last_name','Hopper'),(356,27,'_billing_address_1','2 Bay Rd'),(357,27,'_billing_city','Los Angeles'),(358,27,'_billing_state','CA'),(359,27,'_billing_postcode','90210'),(360,27,'_billing_country','US'),(361,27,'_billing_phone',''),(362,27,'_shipping_first_name','Grace'),(363,27,'_shipping_last_name','Hopper'),(364,27,'_shipping_address_1','2 Bay Rd'),(365,27,'_shipping_city','Los Angeles'),(366,27,'_shipping_state','CA'),(367,27,'_shipping_postcode','90210'),(368,27,'_shipping_country','US'),(369,27,'_shipping_email','grace@example.test'),(370,27,'_shipping_phone',''),(371,27,'_payment_method','bacs'),(372,27,'_payment_method_title','Direct bank transfer'),(373,27,'_transaction_id','fixture-3'),(374,27,'_date_paid','1788433200'),(375,27,'_paid_date','2026-09-03 11:00:00'),(376,28,'_order_key','wc_order_RfuyLsEExw1H5'),(377,28,'_customer_user','0'),(378,28,'_customer_ip_address','127.0.0.1'),(379,28,'_customer_user_agent','WP CLI 2.12.0'),(380,28,'_created_via','checkout'),(381,28,'_download_permissions_granted','yes'),(382,28,'_recorded_sales','yes'),(383,28,'_recorded_coupon_usage_counts','yes'),(384,28,'_new_order_email_sent','false'),(385,28,'_order_stock_reduced','yes'),(386,28,'_order_currency','AUD'),(387,28,'_cart_discount','0'),(388,28,'_cart_discount_tax','0'),(389,28,'_order_shipping','25'),(390,28,'_order_shipping_tax','0'),(391,28,'_order_tax','0'),(392,28,'_order_total','80.00'),(393,28,'_order_version','11.2.1'),(394,28,'_prices_include_tax','no'),(395,28,'_billing_address_index','          '),(396,28,'_shipping_address_index','         '),(397,28,'_billing_first_name','Kiri'),(398,28,'_billing_last_name','Guest'),(399,28,'_billing_address_1','3 Quay St'),(400,28,'_billing_city','Wellington'),(401,28,'_billing_state',''),(402,28,'_billing_postcode','6011'),(403,28,'_billing_country','NZ'),(404,28,'_billing_email','kiri@example.test'),(405,28,'_billing_phone',''),(406,28,'_shipping_first_name','Kiri'),(407,28,'_shipping_last_name','Guest'),(408,28,'_shipping_address_1','3 Quay St'),(409,28,'_shipping_city','Wellington'),(410,28,'_shipping_state',''),(411,28,'_shipping_postcode','6011'),(412,28,'_shipping_country','NZ'),(413,28,'_shipping_email','kiri@example.test'),(414,28,'_shipping_phone',''),(415,28,'_payment_method','bacs'),(416,28,'_payment_method_title','Direct bank transfer'),(417,28,'_transaction_id','fixture-4'),(418,28,'_date_completed','1793053108'),(419,28,'_date_paid','1788524100'),(420,28,'_paid_date','2026-09-04 12:15:00'),(421,28,'_completed_date','2026-10-26 22:18:28'),(422,29,'_order_key','wc_order_Iapi6zZuIf6WO'),(423,29,'_customer_user','3'),(424,29,'_customer_ip_address','127.0.0.1'),(425,29,'_customer_user_agent','WP CLI 2.12.0'),(426,29,'_created_via','checkout'),(427,29,'_download_permissions_granted','no'),(428,29,'_recorded_sales','yes'),(429,29,'_recorded_coupon_usage_counts','yes'),(430,29,'_new_order_email_sent','false'),(431,29,'_order_stock_reduced','yes'),(432,29,'_billing_email','grace@example.test'),(433,29,'_order_currency','AUD'),(434,29,'_cart_discount','5'),(435,29,'_cart_discount_tax','0.21'),(436,29,'_order_shipping','15'),(437,29,'_order_shipping_tax','1.09'),(438,29,'_order_tax','1.46'),(439,29,'_order_total','82.50'),(440,29,'_order_version','11.2.1'),(441,29,'_prices_include_tax','no'),(442,29,'_billing_address_index','         grace@example.test '),(443,29,'_shipping_address_index','         '),(444,29,'_billing_first_name','Grace'),(445,29,'_billing_last_name','Hopper'),(446,29,'_billing_address_1','2 Bay Rd'),(447,29,'_billing_city','Los Angeles'),(448,29,'_billing_state','CA'),(449,29,'_billing_postcode','90210'),(450,29,'_billing_country','US'),(451,29,'_billing_phone',''),(452,29,'_shipping_first_name','Grace'),(453,29,'_shipping_last_name','Hopper'),(454,29,'_shipping_address_1','2 Bay Rd'),(455,29,'_shipping_city','Los Angeles'),(456,29,'_shipping_state','CA'),(457,29,'_shipping_postcode','90210'),(458,29,'_shipping_country','US'),(459,29,'_shipping_email','grace@example.test'),(460,29,'_shipping_phone',''),(461,20,'_used_by','3'),(462,29,'_payment_method','bacs'),(463,29,'_payment_method_title','Direct bank transfer'),(464,29,'_transaction_id','fixture-5'),(465,30,'_order_key','wc_order_sgjUAJZF0bmoL'),(466,30,'_customer_user','2'),(467,30,'_customer_ip_address','127.0.0.1'),(468,30,'_customer_user_agent','WP CLI 2.12.0'),(469,30,'_created_via','checkout'),(470,30,'_download_permissions_granted','yes'),(471,30,'_recorded_sales','yes'),(472,30,'_recorded_coupon_usage_counts','yes'),(473,30,'_new_order_email_sent','false'),(474,30,'_order_stock_reduced','yes'),(475,30,'_billing_email','ada@example.test'),(476,30,'_order_currency','AUD'),(477,30,'_cart_discount','8'),(478,30,'_cart_discount_tax','0.8'),(479,30,'_order_shipping','10'),(480,30,'_order_shipping_tax','1'),(481,30,'_order_tax','9.2'),(482,30,'_order_total','112.20'),(483,30,'_order_version','11.2.1'),(484,30,'_prices_include_tax','no'),(485,30,'_billing_address_index','         ada@example.test '),(486,30,'_shipping_address_index','         '),(487,30,'_billing_first_name','Ada'),(488,30,'_billing_last_name','Lovelace'),(489,30,'_billing_address_1','1 Harbour St'),(490,30,'_billing_city','Brisbane'),(491,30,'_billing_state','QLD'),(492,30,'_billing_postcode','4000'),(493,30,'_billing_country','AU'),(494,30,'_billing_phone','0400000000'),(495,30,'_shipping_first_name','Ada'),(496,30,'_shipping_last_name','Lovelace'),(497,30,'_shipping_address_1','1 Harbour St'),(498,30,'_shipping_city','Brisbane'),(499,30,'_shipping_state','QLD'),(500,30,'_shipping_postcode','4000'),(501,30,'_shipping_country','AU'),(502,30,'_shipping_email','ada@example.test'),(503,30,'_shipping_phone','0400000000'),(504,21,'_used_by','2'),(505,30,'_payment_method','bacs'),(506,30,'_payment_method_title','Direct bank transfer'),(507,30,'_transaction_id','fixture-6'),(508,30,'_date_completed','1793053109'),(509,30,'_date_paid','1788703200'),(510,30,'_paid_date','2026-09-06 14:00:00'),(511,30,'_completed_date','2026-10-26 22:18:29'),(512,31,'_order_currency','AUD'),(513,31,'_cart_discount','0'),(514,31,'_cart_discount_tax','0'),(515,31,'_order_shipping','0'),(516,31,'_order_shipping_tax','0'),(517,31,'_order_tax','0'),(518,31,'_order_total','-112.20'),(519,31,'_order_version','11.2.1'),(520,31,'_prices_include_tax','no'),(521,31,'_refund_amount','112.20'),(522,31,'_refunded_by','0'),(523,31,'_refunded_payment',''),(524,31,'_refund_reason','fixture full refund'),(525,31,'_refund_type','full'),(526,32,'_order_key','wc_order_Wa8V1NigO1VT7'),(527,32,'_customer_user','0'),(528,32,'_customer_ip_address','127.0.0.1'),(529,32,'_customer_user_agent','WP CLI 2.12.0'),(530,32,'_created_via','checkout'),(531,32,'_download_permissions_granted','no'),(532,32,'_recorded_sales','no'),(533,32,'_recorded_coupon_usage_counts','no'),(534,32,'_new_order_email_sent','false'),(535,32,'_order_stock_reduced','no'),(536,32,'_order_currency','AUD'),(537,32,'_cart_discount','0'),(538,32,'_cart_discount_tax','0'),(539,32,'_order_shipping','10'),(540,32,'_order_shipping_tax','1'),(541,32,'_order_tax','3.67'),(542,32,'_order_total','51.32'),(543,32,'_order_version','11.2.1'),(544,32,'_prices_include_tax','no'),(545,32,'_billing_address_index','          '),(546,32,'_shipping_address_index','         '),(547,32,'_billing_first_name','Ada'),(548,32,'_billing_last_name','Lovelace'),(549,32,'_billing_address_1','1 Harbour St'),(550,32,'_billing_city','Brisbane'),(551,32,'_billing_state','QLD'),(552,32,'_billing_postcode','4000'),(553,32,'_billing_country','AU'),(554,32,'_billing_email','ada@example.test'),(555,32,'_billing_phone','0400000000'),(556,32,'_shipping_first_name','Ada'),(557,32,'_shipping_last_name','Lovelace'),(558,32,'_shipping_address_1','1 Harbour St'),(559,32,'_shipping_city','Brisbane'),(560,32,'_shipping_state','QLD'),(561,32,'_shipping_postcode','4000'),(562,32,'_shipping_country','AU'),(563,32,'_shipping_email','ada@example.test'),(564,32,'_shipping_phone','0400000000'),(565,32,'_payment_method','bacs'),(566,32,'_payment_method_title','Direct bank transfer'),(567,32,'_transaction_id','fixture-7'),(568,33,'_order_key','wc_order_l5kPDnwghhvHh'),(569,33,'_customer_user','2'),(570,33,'_customer_ip_address','127.0.0.1'),(571,33,'_customer_user_agent','WP CLI 2.12.0'),(572,33,'_created_via','checkout'),(573,33,'_download_permissions_granted','yes'),(574,33,'_recorded_sales','yes'),(575,33,'_recorded_coupon_usage_counts','yes'),(576,33,'_new_order_email_sent','false'),(577,33,'_order_stock_reduced','yes'),(578,33,'_billing_email','ada@example.test'),(579,33,'_order_currency','AUD'),(580,33,'_cart_discount','0'),(581,33,'_cart_discount_tax','0'),(582,33,'_order_shipping','0'),(583,33,'_order_shipping_tax','0'),(584,33,'_order_tax','15.55'),(585,33,'_order_total','177.54'),(586,33,'_order_version','11.2.1'),(587,33,'_prices_include_tax','no'),(588,33,'_billing_address_index','         ada@example.test '),(589,33,'_shipping_address_index','         '),(590,33,'_billing_first_name','Ada'),(591,33,'_billing_last_name','Lovelace'),(592,33,'_billing_address_1','1 Harbour St'),(593,33,'_billing_city','Brisbane'),(594,33,'_billing_state','QLD'),(595,33,'_billing_postcode','4000'),(596,33,'_billing_country','AU'),(597,33,'_billing_phone','0400000000'),(598,33,'_shipping_first_name','Ada'),(599,33,'_shipping_last_name','Lovelace'),(600,33,'_shipping_address_1','1 Harbour St'),(601,33,'_shipping_city','Brisbane'),(602,33,'_shipping_state','QLD'),(603,33,'_shipping_postcode','4000'),(604,33,'_shipping_country','AU'),(605,33,'_shipping_email','ada@example.test'),(606,33,'_shipping_phone','0400000000'),(607,33,'_payment_method','bacs'),(608,33,'_payment_method_title','Direct bank transfer'),(609,33,'_transaction_id','fixture-8'),(610,33,'_date_completed','1793053110'),(611,33,'_date_paid','1788883200'),(612,33,'_paid_date','2026-09-08 16:00:00'),(613,33,'_completed_date','2026-10-26 22:18:30'),(614,34,'_order_currency','AUD'),(615,34,'_cart_discount','0'),(616,34,'_cart_discount_tax','0'),(617,34,'_order_shipping','0'),(618,34,'_order_shipping_tax','0'),(619,34,'_order_tax','0'),(620,34,'_order_total','-10.00'),(621,34,'_order_version','11.2.1'),(622,34,'_prices_include_tax','no'),(623,34,'_refund_amount','10.00'),(624,34,'_refunded_by','0'),(625,34,'_refunded_payment',''),(626,34,'_refund_reason','fixture partial refund'),(627,34,'_refund_type','partial'),(628,35,'_order_key','wc_order_0HdMT6xawLbwG'),(629,35,'_customer_user','0'),(630,35,'_customer_ip_address','127.0.0.1'),(631,35,'_customer_user_agent','WP CLI 2.12.0'),(632,35,'_created_via','checkout'),(633,35,'_download_permissions_granted','yes'),(634,35,'_recorded_sales','yes'),(635,35,'_recorded_coupon_usage_counts','yes'),(636,35,'_new_order_email_sent','false'),(637,35,'_order_stock_reduced','yes'),(638,35,'_order_currency','AUD'),(639,35,'_cart_discount','0'),(640,35,'_cart_discount_tax','0'),(641,35,'_order_shipping','0'),(642,35,'_order_shipping_tax','0'),(643,35,'_order_tax','0'),(644,35,'_order_total','100.00'),(645,35,'_order_version','11.2.1'),(646,35,'_prices_include_tax','no'),(647,35,'_billing_address_index','          '),(648,35,'_shipping_address_index','         '),(649,35,'_billing_first_name','Grace'),(650,35,'_billing_last_name','Hopper'),(651,35,'_billing_address_1','2 Bay Rd'),(652,35,'_billing_city','Los Angeles'),(653,35,'_billing_state','CA'),(654,35,'_billing_postcode','90210'),(655,35,'_billing_country','US'),(656,35,'_billing_email','grace@example.test'),(657,35,'_billing_phone',''),(658,35,'_shipping_first_name','Grace'),(659,35,'_shipping_last_name','Hopper'),(660,35,'_shipping_address_1','2 Bay Rd'),(661,35,'_shipping_city','Los Angeles'),(662,35,'_shipping_state','CA'),(663,35,'_shipping_postcode','90210'),(664,35,'_shipping_country','US'),(665,35,'_shipping_email','grace@example.test'),(666,35,'_shipping_phone',''),(667,35,'_payment_method','bacs'),(668,35,'_payment_method_title','Direct bank transfer'),(669,35,'_transaction_id','fixture-9'),(670,35,'_date_completed','1793053111'),(671,35,'_date_paid','1788973200'),(672,35,'_paid_date','2026-09-09 17:00:00'),(673,35,'_completed_date','2026-10-26 22:18:31'),(674,36,'_order_key','wc_order_iYLq5zSOIZfun'),(675,36,'_customer_user','3'),(676,36,'_customer_ip_address','127.0.0.1'),(677,36,'_customer_user_agent','WP CLI 2.12.0'),(678,36,'_created_via','checkout'),(679,36,'_download_permissions_granted','no'),(680,36,'_recorded_sales','no'),(681,36,'_recorded_coupon_usage_counts','yes'),(682,36,'_new_order_email_sent','false'),(683,36,'_order_stock_reduced','no'),(684,36,'_billing_email','grace@example.test'),(685,36,'_order_currency','AUD'),(686,36,'_cart_discount','8.8'),(687,36,'_cart_discount_tax','0.73'),(688,36,'_order_shipping','15'),(689,36,'_order_shipping_tax','1.09'),(690,36,'_order_tax','2.93'),(691,36,'_order_total','54.22'),(692,36,'_order_version','11.2.1'),(693,36,'_prices_include_tax','no'),(694,36,'_billing_address_index','         grace@example.test '),(695,36,'_shipping_address_index','         '),(696,36,'_billing_first_name','Grace'),(697,36,'_billing_last_name','Hopper'),(698,36,'_billing_address_1','2 Bay Rd'),(699,36,'_billing_city','Los Angeles'),(700,36,'_billing_state','CA'),(701,36,'_billing_postcode','90210'),(702,36,'_billing_country','US'),(703,36,'_billing_phone',''),(704,36,'_shipping_first_name','Grace'),(705,36,'_shipping_last_name','Hopper'),(706,36,'_shipping_address_1','2 Bay Rd'),(707,36,'_shipping_city','Los Angeles'),(708,36,'_shipping_state','CA'),(709,36,'_shipping_postcode','90210'),(710,36,'_shipping_country','US'),(711,36,'_shipping_email','grace@example.test'),(712,36,'_shipping_phone',''),(713,24,'_used_by','3'),(714,36,'_payment_method','bacs'),(715,36,'_payment_method_title','Direct bank transfer'),(716,36,'_transaction_id','fixture-10'),(717,37,'_order_key','wc_order_qkgrkHPTzd16Q'),(718,37,'_customer_user','0'),(719,37,'_customer_ip_address','127.0.0.1'),(720,37,'_customer_user_agent','WP CLI 2.12.0'),(721,37,'_created_via','checkout'),(722,37,'_download_permissions_granted','no'),(723,37,'_recorded_sales','no'),(724,37,'_recorded_coupon_usage_counts','no'),(725,37,'_new_order_email_sent','false'),(726,37,'_order_stock_reduced','no'),(727,37,'_order_currency','AUD'),(728,37,'_cart_discount','0'),(729,37,'_cart_discount_tax','0'),(730,37,'_order_shipping','25'),(731,37,'_order_shipping_tax','0'),(732,37,'_order_tax','0'),(733,37,'_order_total','44.95'),(734,37,'_order_version','11.2.1'),(735,37,'_prices_include_tax','no'),(736,37,'_billing_address_index','          '),(737,37,'_shipping_address_index','         '),(738,37,'_billing_first_name','Kiri'),(739,37,'_billing_last_name','Guest'),(740,37,'_billing_address_1','3 Quay St'),(741,37,'_billing_city','Wellington'),(742,37,'_billing_state',''),(743,37,'_billing_postcode','6011'),(744,37,'_billing_country','NZ'),(745,37,'_billing_email','kiri@example.test'),(746,37,'_billing_phone',''),(747,37,'_shipping_first_name','Kiri'),(748,37,'_shipping_last_name','Guest'),(749,37,'_shipping_address_1','3 Quay St'),(750,37,'_shipping_city','Wellington'),(751,37,'_shipping_state',''),(752,37,'_shipping_postcode','6011'),(753,37,'_shipping_country','NZ'),(754,37,'_shipping_email','kiri@example.test'),(755,37,'_shipping_phone',''),(756,37,'_payment_method','bacs'),(757,37,'_payment_method_title','Direct bank transfer'),(758,37,'_transaction_id','fixture-11'),(759,38,'_order_key','wc_order_DuiBA7F2nkEaa'),(760,38,'_customer_user','2'),(761,38,'_customer_ip_address','127.0.0.1'),(762,38,'_customer_user_agent','WP CLI 2.12.0'),(763,38,'_created_via','checkout'),(764,38,'_download_permissions_granted','yes'),(765,38,'_recorded_sales','yes'),(766,38,'_recorded_coupon_usage_counts','yes'),(767,38,'_new_order_email_sent','false'),(768,38,'_order_stock_reduced','yes'),(769,38,'_billing_email','ada@example.test'),(770,38,'_order_currency','AUD'),(771,38,'_cart_discount','16.33'),(772,38,'_cart_discount_tax','1.42'),(773,38,'_order_shipping','10'),(774,38,'_order_shipping_tax','1'),(775,38,'_order_tax','8.62'),(776,38,'_order_total','116.62'),(777,38,'_order_version','11.2.1'),(778,38,'_prices_include_tax','no'),(779,38,'_billing_address_index','         ada@example.test '),(780,38,'_shipping_address_index','         '),(781,38,'_billing_first_name','Ada'),(782,38,'_billing_last_name','Lovelace'),(783,38,'_billing_address_1','1 Harbour St'),(784,38,'_billing_city','Brisbane'),(785,38,'_billing_state','QLD'),(786,38,'_billing_postcode','4000'),(787,38,'_billing_country','AU'),(788,38,'_billing_phone','0400000000'),(789,38,'_shipping_first_name','Ada'),(790,38,'_shipping_last_name','Lovelace'),(791,38,'_shipping_address_1','1 Harbour St'),(792,38,'_shipping_city','Brisbane'),(793,38,'_shipping_state','QLD'),(794,38,'_shipping_postcode','4000'),(795,38,'_shipping_country','AU'),(796,38,'_shipping_email','ada@example.test'),(797,38,'_shipping_phone','0400000000'),(798,19,'_used_by','2'),(799,20,'_used_by','2'),(800,38,'_payment_method','bacs'),(801,38,'_payment_method_title','Direct bank transfer'),(802,38,'_transaction_id','fixture-12'),(803,38,'_date_completed','1793053113'),(804,38,'_date_paid','1789243200'),(805,38,'_paid_date','2026-09-12 20:00:00'),(806,38,'_completed_date','2026-10-26 22:18:33');
/*!40000 ALTER TABLE `wp_postmeta` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_posts`
--

DROP TABLE IF EXISTS `wp_posts`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_posts` (
  `ID` bigint unsigned NOT NULL AUTO_INCREMENT,
  `post_author` bigint unsigned NOT NULL DEFAULT '0',
  `post_date` datetime NOT NULL DEFAULT '0000-00-00 00:00:00',
  `post_date_gmt` datetime NOT NULL DEFAULT '0000-00-00 00:00:00',
  `post_content` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `post_title` text CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `post_excerpt` text CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `post_status` varchar(20) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT 'publish',
  `comment_status` varchar(20) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT 'open',
  `ping_status` varchar(20) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT 'open',
  `post_password` varchar(255) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `post_name` varchar(200) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `to_ping` text CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `pinged` text CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `post_modified` datetime NOT NULL DEFAULT '0000-00-00 00:00:00',
  `post_modified_gmt` datetime NOT NULL DEFAULT '0000-00-00 00:00:00',
  `post_content_filtered` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `post_parent` bigint unsigned NOT NULL DEFAULT '0',
  `guid` varchar(255) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `menu_order` int NOT NULL DEFAULT '0',
  `post_type` varchar(20) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT 'post',
  `post_mime_type` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `comment_count` bigint NOT NULL DEFAULT '0',
  PRIMARY KEY (`ID`),
  KEY `post_name` (`post_name`(191)),
  KEY `type_status_date` (`post_type`,`post_status`,`post_date`,`ID`),
  KEY `post_parent` (`post_parent`),
  KEY `post_author` (`post_author`),
  KEY `type_status_author` (`post_type`,`post_status`,`post_author`)
) ENGINE=InnoDB AUTO_INCREMENT=39 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_posts`
--

LOCK TABLES `wp_posts` WRITE;
/*!40000 ALTER TABLE `wp_posts` DISABLE KEYS */;
INSERT INTO `wp_posts` VALUES (1,1,'2026-10-26 22:17:31','2026-10-26 22:17:31','<!-- wp:paragraph -->\n<p>Welcome to WordPress. This is your first post. Edit or delete it, then start writing!</p>\n<!-- /wp:paragraph -->','Hello world!','','publish','open','open','','hello-world','','','2026-10-26 22:17:31','2026-10-26 22:17:31','',0,'https://store.example.test/?p=1',0,'post','',1),(2,1,'2026-10-26 22:17:31','2026-10-26 22:17:31','<!-- wp:paragraph -->\n<p>This is an example page. It\'s different from a blog post because it will stay in one place and will show up in your site navigation (in most themes). Most people start with an About page that introduces them to potential site visitors. It might say something like this:</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:quote -->\n<blockquote class=\"wp-block-quote\">\n<!-- wp:paragraph -->\n<p>Hi there! I\'m a bike messenger by day, aspiring actor by night, and this is my website. I live in Los Angeles, have a great dog named Jack, and I like pi&#241;a coladas. (And gettin\' caught in the rain.)</p>\n<!-- /wp:paragraph -->\n</blockquote>\n<!-- /wp:quote -->\n\n<!-- wp:paragraph -->\n<p>...or something like this:</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:quote -->\n<blockquote class=\"wp-block-quote\">\n<!-- wp:paragraph -->\n<p>The XYZ Doohickey Company was founded in 1971, and has been providing quality doohickeys to the public ever since. Located in Gotham City, XYZ employs over 2,000 people and does all kinds of awesome things for the Gotham community.</p>\n<!-- /wp:paragraph -->\n</blockquote>\n<!-- /wp:quote -->\n\n<!-- wp:paragraph -->\n<p>As a new WordPress user, you should go to <a href=\"https://store.example.test/wp-admin/\">your dashboard</a> to delete this page and create new pages for your content. Have fun!</p>\n<!-- /wp:paragraph -->','Sample Page','','publish','closed','open','','sample-page','','','2026-10-26 22:17:31','2026-10-26 22:17:31','',0,'https://store.example.test/?page_id=2',0,'page','',0),(3,1,'2026-10-26 22:17:31','2026-10-26 22:17:31','<!-- wp:heading -->\n<h2 class=\"wp-block-heading\">Who we are</h2>\n<!-- /wp:heading -->\n<!-- wp:paragraph -->\n<p><strong class=\"privacy-policy-tutorial\">Suggested text: </strong>Our website address is: https://store.example.test.</p>\n<!-- /wp:paragraph -->\n<!-- wp:heading -->\n<h2 class=\"wp-block-heading\">Comments</h2>\n<!-- /wp:heading -->\n<!-- wp:paragraph -->\n<p><strong class=\"privacy-policy-tutorial\">Suggested text: </strong>When visitors leave comments on the site we collect the data shown in the comments form, and also the visitor&#8217;s IP address and browser user agent string to help spam detection.</p>\n<!-- /wp:paragraph -->\n<!-- wp:paragraph -->\n<p>An anonymized string created from your email address (also called a hash) may be provided to the Gravatar service to see if you are using it. The Gravatar service privacy policy is available here: https://automattic.com/privacy/. After approval of your comment, your profile picture is visible to the public in the context of your comment.</p>\n<!-- /wp:paragraph -->\n<!-- wp:heading -->\n<h2 class=\"wp-block-heading\">Media</h2>\n<!-- /wp:heading -->\n<!-- wp:paragraph -->\n<p><strong class=\"privacy-policy-tutorial\">Suggested text: </strong>If you upload images to the website, you should avoid uploading images with embedded location data (EXIF GPS) included. Visitors to the website can download and extract any location data from images on the website.</p>\n<!-- /wp:paragraph -->\n<!-- wp:heading -->\n<h2 class=\"wp-block-heading\">Cookies</h2>\n<!-- /wp:heading -->\n<!-- wp:paragraph -->\n<p><strong class=\"privacy-policy-tutorial\">Suggested text: </strong>If you leave a comment on our site you may opt-in to saving your name, email address and website in cookies. These are for your convenience so that you do not have to fill in your details again when you leave another comment. These cookies will last for one year.</p>\n<!-- /wp:paragraph -->\n<!-- wp:paragraph -->\n<p>If you visit our login page, we will set a temporary cookie to determine if your browser accepts cookies. This cookie contains no personal data and is discarded when you close your browser.</p>\n<!-- /wp:paragraph -->\n<!-- wp:paragraph -->\n<p>When you log in, we will also set up several cookies to save your login information and your screen display choices. Login cookies last for two days, and screen options cookies last for a year. If you select &quot;Remember Me&quot;, your login will persist for two weeks. If you log out of your account, the login cookies will be removed.</p>\n<!-- /wp:paragraph -->\n<!-- wp:paragraph -->\n<p>If you edit or publish an article, an additional cookie will be saved in your browser. This cookie includes no personal data and simply indicates the post ID of the article you just edited. It expires after 1 day.</p>\n<!-- /wp:paragraph -->\n<!-- wp:heading -->\n<h2 class=\"wp-block-heading\">Embedded content from other websites</h2>\n<!-- /wp:heading -->\n<!-- wp:paragraph -->\n<p><strong class=\"privacy-policy-tutorial\">Suggested text: </strong>Articles on this site may include embedded content (e.g. videos, images, articles, etc.). Embedded content from other websites behaves in the exact same way as if the visitor has visited the other website.</p>\n<!-- /wp:paragraph -->\n<!-- wp:paragraph -->\n<p>These websites may collect data about you, use cookies, embed additional third-party tracking, and monitor your interaction with that embedded content, including tracking your interaction with the embedded content if you have an account and are logged in to that website.</p>\n<!-- /wp:paragraph -->\n<!-- wp:heading -->\n<h2 class=\"wp-block-heading\">Who we share your data with</h2>\n<!-- /wp:heading -->\n<!-- wp:paragraph -->\n<p><strong class=\"privacy-policy-tutorial\">Suggested text: </strong>If you request a password reset, your IP address will be included in the reset email.</p>\n<!-- /wp:paragraph -->\n<!-- wp:heading -->\n<h2 class=\"wp-block-heading\">How long we retain your data</h2>\n<!-- /wp:heading -->\n<!-- wp:paragraph -->\n<p><strong class=\"privacy-policy-tutorial\">Suggested text: </strong>If you leave a comment, the comment and its metadata are retained indefinitely. This is so we can recognize and approve any follow-up comments automatically instead of holding them in a moderation queue.</p>\n<!-- /wp:paragraph -->\n<!-- wp:paragraph -->\n<p>For users that register on our website (if any), we also store the personal information they provide in their user profile. All users can see, edit, or delete their personal information at any time (except they cannot change their username). Website administrators can also see and edit that information.</p>\n<!-- /wp:paragraph -->\n<!-- wp:heading -->\n<h2 class=\"wp-block-heading\">What rights you have over your data</h2>\n<!-- /wp:heading -->\n<!-- wp:paragraph -->\n<p><strong class=\"privacy-policy-tutorial\">Suggested text: </strong>If you have an account on this site, or have left comments, you can request to receive an exported file of the personal data we hold about you, including any data you have provided to us. You can also request that we erase any personal data we hold about you. This does not include any data we are obliged to keep for administrative, legal, or security purposes.</p>\n<!-- /wp:paragraph -->\n<!-- wp:heading -->\n<h2 class=\"wp-block-heading\">Where your data is sent</h2>\n<!-- /wp:heading -->\n<!-- wp:paragraph -->\n<p><strong class=\"privacy-policy-tutorial\">Suggested text: </strong>Visitor comments may be checked through an automated spam detection service.</p>\n<!-- /wp:paragraph -->\n','Privacy Policy','','draft','closed','open','','privacy-policy','','','2026-10-26 22:17:31','2026-10-26 22:17:31','',0,'https://store.example.test/?page_id=3',0,'page','',0),(4,0,'2026-10-26 22:17:52','2026-10-26 22:17:52','','woocommerce-placeholder','','inherit','open','closed','','woocommerce-placeholder','','','2026-10-26 22:17:52','2026-10-26 22:17:52','',0,'https://store.example.test/wp-content/uploads/2026/10/woocommerce-placeholder.webp',0,'attachment','image/webp',0),(5,1,'2026-10-26 22:17:52','2026-10-26 22:17:52','','Shop','','publish','closed','closed','','shop','','','2026-10-26 22:17:52','2026-10-26 22:17:52','',0,'https://store.example.test/shop/',0,'page','',0),(6,1,'2026-10-26 22:17:52','2026-10-26 22:17:52','<!-- wp:woocommerce/cart -->\n<div class=\"wp-block-woocommerce-cart alignwide is-loading\"><!-- wp:woocommerce/filled-cart-block -->\n<div class=\"wp-block-woocommerce-filled-cart-block\"><!-- wp:woocommerce/cart-items-block -->\n<div class=\"wp-block-woocommerce-cart-items-block\"><!-- wp:woocommerce/cart-line-items-block -->\n<div class=\"wp-block-woocommerce-cart-line-items-block\"></div>\n<!-- /wp:woocommerce/cart-line-items-block -->\n\n<!-- wp:woocommerce/product-collection {\"queryId\":0,\"query\":{\"perPage\":3,\"pages\":1,\"offset\":0,\"postType\":\"product\",\"order\":\"asc\",\"orderBy\":\"title\",\"search\":\"\",\"exclude\":[],\"inherit\":false,\"taxQuery\":{},\"isProductCollectionBlock\":true,\"featured\":false,\"woocommerceOnSale\":false,\"woocommerceStockStatus\":[\"instock\",\"outofstock\",\"onbackorder\"],\"woocommerceAttributes\":[],\"woocommerceHandPickedProducts\":[],\"filterable\":false,\"relatedBy\":{\"categories\":true,\"tags\":true}},\"tagName\":\"div\",\"displayLayout\":{\"type\":\"flex\",\"columns\":3,\"shrinkColumns\":true},\"dimensions\":{\"widthType\":\"fill\"},\"collection\":\"woocommerce/product-collection/cross-sells\",\"hideControls\":[\"filterable\"],\"queryContextIncludes\":[\"collection\"]} -->\n<div class=\"wp-block-woocommerce-product-collection\"><!-- wp:heading {\"textAlign\":\"left\",\"style\":{\"spacing\":{\"margin\":{\"bottom\":\"1rem\"}}}} -->\n<h2 class=\"wp-block-heading has-text-align-left\" style=\"margin-bottom:1rem\">You may be interested in&hellip;</h2>\n\n<!-- /wp:heading -->\n\n<!-- wp:woocommerce/product-template -->\n<!-- wp:woocommerce/product-image {\"showSaleBadge\":false,\"imageSizing\":\"thumbnail\",\"isDescendentOfQueryLoop\":true} -->\n<!-- wp:woocommerce/product-sale-badge {\"align\":\"right\"} /-->\n<!-- /wp:woocommerce/product-image -->\n\n<!-- wp:post-title {\"textAlign\":\"center\",\"isLink\":true,\"style\":{\"spacing\":{\"margin\":{\"bottom\":\"0.75rem\",\"top\":\"0\"}},\"typography\":{\"lineHeight\":\"1.4\"}},\"fontSize\":\"medium\",\"__woocommerceNamespace\":\"woocommerce/product-collection/product-title\"} /-->\n\n<!-- wp:woocommerce/product-price {\"isDescendentOfQueryLoop\":true,\"textAlign\":\"center\",\"fontSize\":\"small\"} /-->\n\n<!-- wp:woocommerce/product-button {\"textAlign\":\"center\",\"isDescendentOfQueryLoop\":true,\"fontSize\":\"small\"} /-->\n<!-- /wp:woocommerce/product-template --></div>\n<!-- /wp:woocommerce/product-collection --></div>\n\n<!-- /wp:woocommerce/cart-items-block -->\n\n<!-- wp:woocommerce/cart-totals-block -->\n<div class=\"wp-block-woocommerce-cart-totals-block\"><!-- wp:woocommerce/cart-order-summary-block -->\n<div class=\"wp-block-woocommerce-cart-order-summary-block\"><!-- wp:woocommerce/cart-order-summary-heading-block -->\n<div class=\"wp-block-woocommerce-cart-order-summary-heading-block\"></div>\n<!-- /wp:woocommerce/cart-order-summary-heading-block -->\n\n<!-- wp:woocommerce/cart-order-summary-coupon-form-block -->\n<div class=\"wp-block-woocommerce-cart-order-summary-coupon-form-block\"></div>\n<!-- /wp:woocommerce/cart-order-summary-coupon-form-block -->\n\n<!-- wp:woocommerce/cart-order-summary-subtotal-block -->\n<div class=\"wp-block-woocommerce-cart-order-summary-subtotal-block\"></div>\n<!-- /wp:woocommerce/cart-order-summary-subtotal-block -->\n\n<!-- wp:woocommerce/cart-order-summary-fee-block -->\n<div class=\"wp-block-woocommerce-cart-order-summary-fee-block\"></div>\n<!-- /wp:woocommerce/cart-order-summary-fee-block -->\n\n<!-- wp:woocommerce/cart-order-summary-discount-block -->\n<div class=\"wp-block-woocommerce-cart-order-summary-discount-block\"></div>\n<!-- /wp:woocommerce/cart-order-summary-discount-block -->\n\n<!-- wp:woocommerce/cart-order-summary-shipping-block -->\n<div class=\"wp-block-woocommerce-cart-order-summary-shipping-block\"></div>\n<!-- /wp:woocommerce/cart-order-summary-shipping-block -->\n\n<!-- wp:woocommerce/cart-order-summary-taxes-block -->\n<div class=\"wp-block-woocommerce-cart-order-summary-taxes-block\"></div>\n<!-- /wp:woocommerce/cart-order-summary-taxes-block --></div>\n<!-- /wp:woocommerce/cart-order-summary-block -->\n\n<!-- wp:woocommerce/cart-express-payment-block -->\n<div class=\"wp-block-woocommerce-cart-express-payment-block\"></div>\n<!-- /wp:woocommerce/cart-express-payment-block -->\n\n<!-- wp:woocommerce/proceed-to-checkout-block -->\n<div class=\"wp-block-woocommerce-proceed-to-checkout-block\"></div>\n<!-- /wp:woocommerce/proceed-to-checkout-block -->\n\n<!-- wp:woocommerce/cart-accepted-payment-methods-block -->\n<div class=\"wp-block-woocommerce-cart-accepted-payment-methods-block\"></div>\n<!-- /wp:woocommerce/cart-accepted-payment-methods-block --></div>\n<!-- /wp:woocommerce/cart-totals-block --></div>\n<!-- /wp:woocommerce/filled-cart-block -->\n\n<!-- wp:woocommerce/empty-cart-block -->\n<div class=\"wp-block-woocommerce-empty-cart-block\"><!-- wp:pattern {\"slug\":\"woocommerce/cart-empty-message\"} /-->\n\n<!-- wp:separator {\"className\":\"is-style-dots\"} -->\n<hr class=\"wp-block-separator has-alpha-channel-opacity is-style-dots\"/>\n<!-- /wp:separator -->\n\n<!-- wp:pattern {\"slug\":\"woocommerce/cart-new-in-store-message\"} /-->\n\n<!-- wp:woocommerce/product-new {\"columns\":4,\"rows\":1} /--></div>\n<!-- /wp:woocommerce/empty-cart-block --></div>\n<!-- /wp:woocommerce/cart -->','Cart','','publish','closed','closed','','cart','','','2026-10-26 22:17:52','2026-10-26 22:17:52','',0,'https://store.example.test/cart/',0,'page','',0),(7,1,'2026-10-26 22:17:52','2026-10-26 22:17:52','<!-- wp:woocommerce/checkout -->\n<div class=\"wp-block-woocommerce-checkout alignwide wc-block-checkout is-loading\"><!-- wp:woocommerce/checkout-fields-block -->\n<div class=\"wp-block-woocommerce-checkout-fields-block\"><!-- wp:woocommerce/checkout-express-payment-block -->\n<div class=\"wp-block-woocommerce-checkout-express-payment-block\"></div>\n<!-- /wp:woocommerce/checkout-express-payment-block -->\n\n<!-- wp:woocommerce/checkout-contact-information-block -->\n<div class=\"wp-block-woocommerce-checkout-contact-information-block\"></div>\n<!-- /wp:woocommerce/checkout-contact-information-block -->\n\n<!-- wp:woocommerce/checkout-shipping-method-block -->\n<div class=\"wp-block-woocommerce-checkout-shipping-method-block\"></div>\n<!-- /wp:woocommerce/checkout-shipping-method-block -->\n\n<!-- wp:woocommerce/checkout-pickup-options-block -->\n<div class=\"wp-block-woocommerce-checkout-pickup-options-block\"></div>\n<!-- /wp:woocommerce/checkout-pickup-options-block -->\n\n<!-- wp:woocommerce/checkout-shipping-address-block -->\n<div class=\"wp-block-woocommerce-checkout-shipping-address-block\"></div>\n<!-- /wp:woocommerce/checkout-shipping-address-block -->\n\n<!-- wp:woocommerce/checkout-billing-address-block -->\n<div class=\"wp-block-woocommerce-checkout-billing-address-block\"></div>\n<!-- /wp:woocommerce/checkout-billing-address-block -->\n\n<!-- wp:woocommerce/checkout-shipping-methods-block -->\n<div class=\"wp-block-woocommerce-checkout-shipping-methods-block\"></div>\n<!-- /wp:woocommerce/checkout-shipping-methods-block -->\n\n<!-- wp:woocommerce/checkout-payment-block -->\n<div class=\"wp-block-woocommerce-checkout-payment-block\"></div>\n<!-- /wp:woocommerce/checkout-payment-block -->\n\n<!-- wp:woocommerce/checkout-additional-information-block -->\n<div class=\"wp-block-woocommerce-checkout-additional-information-block\"></div>\n<!-- /wp:woocommerce/checkout-additional-information-block -->\n\n<!-- wp:woocommerce/checkout-order-note-block -->\n<div class=\"wp-block-woocommerce-checkout-order-note-block\"></div>\n<!-- /wp:woocommerce/checkout-order-note-block -->\n\n<!-- wp:woocommerce/checkout-terms-block -->\n<div class=\"wp-block-woocommerce-checkout-terms-block\"></div>\n<!-- /wp:woocommerce/checkout-terms-block -->\n\n<!-- wp:woocommerce/checkout-actions-block -->\n<div class=\"wp-block-woocommerce-checkout-actions-block\"></div>\n<!-- /wp:woocommerce/checkout-actions-block --></div>\n<!-- /wp:woocommerce/checkout-fields-block -->\n\n<!-- wp:woocommerce/checkout-totals-block -->\n<div class=\"wp-block-woocommerce-checkout-totals-block\"><!-- wp:woocommerce/checkout-order-summary-block -->\n<div class=\"wp-block-woocommerce-checkout-order-summary-block\"><!-- wp:woocommerce/checkout-order-summary-cart-items-block -->\n<div class=\"wp-block-woocommerce-checkout-order-summary-cart-items-block\"></div>\n<!-- /wp:woocommerce/checkout-order-summary-cart-items-block -->\n\n<!-- wp:woocommerce/checkout-order-summary-coupon-form-block -->\n<div class=\"wp-block-woocommerce-checkout-order-summary-coupon-form-block\"></div>\n<!-- /wp:woocommerce/checkout-order-summary-coupon-form-block -->\n\n<!-- wp:woocommerce/checkout-order-summary-subtotal-block -->\n<div class=\"wp-block-woocommerce-checkout-order-summary-subtotal-block\"></div>\n<!-- /wp:woocommerce/checkout-order-summary-subtotal-block -->\n\n<!-- wp:woocommerce/checkout-order-summary-fee-block -->\n<div class=\"wp-block-woocommerce-checkout-order-summary-fee-block\"></div>\n<!-- /wp:woocommerce/checkout-order-summary-fee-block -->\n\n<!-- wp:woocommerce/checkout-order-summary-discount-block -->\n<div class=\"wp-block-woocommerce-checkout-order-summary-discount-block\"></div>\n<!-- /wp:woocommerce/checkout-order-summary-discount-block -->\n\n<!-- wp:woocommerce/checkout-order-summary-shipping-block -->\n<div class=\"wp-block-woocommerce-checkout-order-summary-shipping-block\"></div>\n<!-- /wp:woocommerce/checkout-order-summary-shipping-block -->\n\n<!-- wp:woocommerce/checkout-order-summary-taxes-block -->\n<div class=\"wp-block-woocommerce-checkout-order-summary-taxes-block\"></div>\n<!-- /wp:woocommerce/checkout-order-summary-taxes-block --></div>\n<!-- /wp:woocommerce/checkout-order-summary-block --></div>\n<!-- /wp:woocommerce/checkout-totals-block --></div>\n<!-- /wp:woocommerce/checkout -->','Checkout','','publish','closed','closed','','checkout','','','2026-10-26 22:17:52','2026-10-26 22:17:52','',0,'https://store.example.test/checkout/',0,'page','',0),(8,1,'2026-10-26 22:17:52','2026-10-26 22:17:52','<!-- wp:shortcode -->[woocommerce_my_account]<!-- /wp:shortcode -->','My account','','publish','closed','closed','','my-account','','','2026-10-26 22:17:52','2026-10-26 22:17:52','',0,'https://store.example.test/my-account/',0,'page','',0),(9,1,'2026-10-26 22:17:52','0000-00-00 00:00:00','<!-- wp:paragraph -->\n<p><b>This is a sample page.</b></p>\n<!-- /wp:paragraph -->\n\n<!-- wp:heading -->\n<h2 class=\"wp-block-heading\">Overview</h2>\n<!-- /wp:heading -->\n\n<!-- wp:paragraph -->\n<p>Our refund and returns policy lasts 30 days. If 30 days have passed since your purchase, we can’t offer you a full refund or exchange.</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:paragraph -->\n<p>To be eligible for a return, your item must be unused and in the same condition that you received it. It must also be in the original packaging.</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:paragraph -->\n<p>Several types of goods are exempt from being returned. Perishable goods such as food, flowers, newspapers or magazines cannot be returned. We also do not accept products that are intimate or sanitary goods, hazardous materials, or flammable liquids or gases.</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:paragraph -->\n<p>Additional non-returnable items:</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:list -->\n<ul>\n<li>Gift cards</li>\n<li>Downloadable software products</li>\n<li>Some health and personal care items</li>\n</ul>\n<!-- /wp:list -->\n\n<!-- wp:paragraph -->\n<p>To complete your return, we require a receipt or proof of purchase.</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:paragraph -->\n<p>Please do not send your purchase back to the manufacturer.</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:paragraph -->\n<p>There are certain situations where only partial refunds are granted:</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:list -->\n<ul>\n<li>Book with obvious signs of use</li>\n<li>CD, DVD, VHS tape, software, video game, cassette tape, or vinyl record that has been opened.</li>\n<li>Any item not in its original condition, is damaged or missing parts for reasons not due to our error.</li>\n<li>Any item that is returned more than 30 days after delivery</li>\n</ul>\n<!-- /wp:list -->\n\n<!-- wp:heading -->\n<h2 class=\"wp-block-heading\">Refunds</h2>\n<!-- /wp:heading -->\n\n<!-- wp:paragraph -->\n<p>Once your return is received and inspected, we will send you an email to notify you that we have received your returned item. We will also notify you of the approval or rejection of your refund.</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:paragraph -->\n<p>If you are approved, then your refund will be processed, and a credit will automatically be applied to your credit card or original method of payment, within a certain amount of days.</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:heading {\"level\":3} -->\n<h3 class=\"wp-block-heading\">Late or missing refunds</h3>\n<!-- /wp:heading -->\n\n<!-- wp:paragraph -->\n<p>If you haven’t received a refund yet, first check your bank account again.</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:paragraph -->\n<p>Then contact your credit card company, it may take some time before your refund is officially posted.</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:paragraph -->\n<p>Next contact your bank. There is often some processing time before a refund is posted.</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:paragraph -->\n<p>If you’ve done all of this and you still have not received your refund yet, please contact us at {email address}.</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:heading {\"level\":3} -->\n<h3 class=\"wp-block-heading\">Sale items</h3>\n<!-- /wp:heading -->\n\n<!-- wp:paragraph -->\n<p>Only regular priced items may be refunded. Sale items cannot be refunded.</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:heading -->\n<h2 class=\"wp-block-heading\">Exchanges</h2>\n<!-- /wp:heading -->\n\n<!-- wp:paragraph -->\n<p>We only replace items if they are defective or damaged. If you need to exchange it for the same item, send us an email at {email address} and send your item to: {physical address}.</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:heading -->\n<h2 class=\"wp-block-heading\">Gifts</h2>\n<!-- /wp:heading -->\n\n<!-- wp:paragraph -->\n<p>If the item was marked as a gift when purchased and shipped directly to you, you’ll receive a gift credit for the value of your return. Once the returned item is received, a gift certificate will be mailed to you.</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:paragraph -->\n<p>If the item wasn’t marked as a gift when purchased, or the gift giver had the order shipped to themselves to give to you later, we will send a refund to the gift giver and they will find out about your return.</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:heading -->\n<h2 class=\"wp-block-heading\">Shipping returns</h2>\n<!-- /wp:heading -->\n\n<!-- wp:paragraph -->\n<p>To return your product, you should mail your product to: {physical address}.</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:paragraph -->\n<p>You will be responsible for paying for your own shipping costs for returning your item. Shipping costs are non-refundable. If you receive a refund, the cost of return shipping will be deducted from your refund.</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:paragraph -->\n<p>Depending on where you live, the time it may take for your exchanged product to reach you may vary.</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:paragraph -->\n<p>If you are returning more expensive items, you may consider using a trackable shipping service or purchasing shipping insurance. We don’t guarantee that we will receive your returned item.</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:heading -->\n<h2 class=\"wp-block-heading\">Need help?</h2>\n<!-- /wp:heading -->\n\n<!-- wp:paragraph -->\n<p>Contact us at {email} for questions related to refunds and returns.</p>\n<!-- /wp:paragraph -->','Refund and Returns Policy','','draft','closed','closed','','refund_returns','','','2026-10-26 22:17:52','0000-00-00 00:00:00','',0,'https://store.example.test/?page_id=9',0,'page','',0),(10,0,'2026-10-26 22:17:54','2026-10-26 22:17:54','','Harbour mug','','publish','open','closed','','harbour-mug','','','2026-10-26 22:17:54','2026-10-26 22:17:54','',0,'https://store.example.test/product/harbour-mug/',0,'product','',0),(11,0,'2026-10-26 22:17:55','2026-10-26 22:17:55','','Field guide','','publish','open','closed','','field-guide','','','2026-10-26 22:17:55','2026-10-26 22:17:55','',0,'https://store.example.test/product/field-guide/',0,'product','',0),(12,0,'2026-10-26 22:17:55','2026-10-26 22:17:55','','Poster','','publish','open','closed','','poster','','','2026-10-26 22:17:55','2026-10-26 22:17:55','',0,'https://store.example.test/product/poster/',0,'product','',0),(13,0,'2026-10-26 22:17:55','2026-10-26 22:17:55','','Desk lamp','','publish','open','closed','','desk-lamp','','','2026-10-26 22:17:55','2026-10-26 22:17:55','',0,'https://store.example.test/product/desk-lamp/',0,'product','',0),(14,0,'2026-10-26 22:17:55','2026-10-26 22:17:55','','Gift card','','publish','open','closed','','gift-card','','','2026-10-26 22:17:55','2026-10-26 22:17:55','',0,'https://store.example.test/product/gift-card/',0,'product','',0),(15,0,'2026-10-26 22:17:55','2026-10-26 22:17:55','','Harbour tee','','publish','open','closed','','harbour-tee','','','2026-10-26 22:17:57','2026-10-26 22:17:57','',0,'https://store.example.test/product/harbour-tee/',0,'product','',0),(16,0,'2026-10-26 22:17:56','2026-10-26 22:17:56','','Harbour tee - S','pa_size: S','publish','closed','closed','','harbour-tee-s','','','2026-10-26 22:17:56','2026-10-26 22:17:56','',15,'https://store.example.test/?post_type=product_variation&p=16',0,'product_variation','',0),(17,0,'2026-10-26 22:17:56','2026-10-26 22:17:56','','Harbour tee - M','pa_size: M','publish','closed','closed','','harbour-tee-m','','','2026-10-26 22:17:56','2026-10-26 22:17:56','',15,'https://store.example.test/?post_type=product_variation&p=17',0,'product_variation','',0),(18,0,'2026-10-26 22:17:56','2026-10-26 22:17:56','','Harbour tee - L','pa_size: L','publish','closed','closed','','harbour-tee-l','','','2026-10-26 22:17:56','2026-10-26 22:17:56','',15,'https://store.example.test/?post_type=product_variation&p=18',0,'product_variation','',0),(19,0,'2026-10-26 22:17:56','2026-10-26 22:17:56','','pct10','','publish','closed','closed','','pct10','','','2026-10-26 22:17:56','2026-10-26 22:17:56','',0,'https://store.example.test/?post_type=shop_coupon&p=19',0,'shop_coupon','',0),(20,0,'2026-10-26 22:17:56','2026-10-26 22:17:56','','cart5','','publish','closed','closed','','cart5','','','2026-10-26 22:17:56','2026-10-26 22:17:56','',0,'https://store.example.test/?post_type=shop_coupon&p=20',0,'shop_coupon','',0),(21,0,'2026-10-26 22:17:56','2026-10-26 22:17:56','','line2','','publish','closed','closed','','line2','','','2026-10-26 22:17:56','2026-10-26 22:17:56','',0,'https://store.example.test/?post_type=shop_coupon&p=21',0,'shop_coupon','',0),(22,0,'2026-10-26 22:17:56','2026-10-26 22:17:56','','freeship','','publish','closed','closed','','freeship','','','2026-10-26 22:17:56','2026-10-26 22:17:56','',0,'https://store.example.test/?post_type=shop_coupon&p=22',0,'shop_coupon','',0),(23,0,'2026-10-26 22:17:56','2026-10-26 22:17:56','','pct15nosale','','publish','closed','closed','','pct15nosale','','','2026-10-26 22:17:56','2026-10-26 22:17:56','',0,'https://store.example.test/?post_type=shop_coupon&p=23',0,'shop_coupon','',0),(24,0,'2026-10-26 22:17:56','2026-10-26 22:17:56','','solo20','','publish','closed','closed','','solo20','','','2026-10-26 22:17:56','2026-10-26 22:17:56','',0,'https://store.example.test/?post_type=shop_coupon&p=24',0,'shop_coupon','',0),(25,1,'2026-09-01 09:00:00','2026-09-01 09:00:00','','Order &ndash; September 1, 2026 @ 09:00 AM','Leave at the door, please.','wc-completed','open','closed','wc_order_SZLocxUIjWiNT','order-oct-26-2026-1018-pm','','','2026-10-26 22:18:26','2026-10-26 22:18:26','',0,'https://store.example.test/?post_type=shop_order&#038;p=25',0,'shop_order','',3),(26,1,'2026-09-02 10:30:00','2026-09-02 10:30:00','','Order &ndash; September 2, 2026 @ 10:30 AM','','wc-completed','open','closed','wc_order_1wa7sJNyWh1Pg','order-oct-26-2026-1018-pm-2','','','2026-10-26 22:18:27','2026-10-26 22:18:27','',0,'https://store.example.test/?post_type=shop_order&#038;p=26',0,'shop_order','',3),(27,1,'2026-09-03 11:00:00','2026-09-03 11:00:00','','Order &ndash; September 3, 2026 @ 11:00 AM','','wc-processing','open','closed','wc_order_2jkklmsJU9vMZ','order-oct-26-2026-1018-pm-3','','','2026-10-26 22:18:27','2026-10-26 22:18:27','',0,'https://store.example.test/?post_type=shop_order&#038;p=27',0,'shop_order','',3),(28,1,'2026-09-04 12:15:00','2026-09-04 12:15:00','','Order &ndash; September 4, 2026 @ 12:15 PM','','wc-completed','open','closed','wc_order_RfuyLsEExw1H5','order-oct-26-2026-1018-pm-4','','','2026-10-26 22:18:28','2026-10-26 22:18:28','',0,'https://store.example.test/?post_type=shop_order&#038;p=28',0,'shop_order','',3),(29,1,'2026-09-05 13:00:00','2026-09-05 13:00:00','','Order &ndash; September 5, 2026 @ 01:00 PM','','wc-on-hold','open','closed','wc_order_Iapi6zZuIf6WO','order-oct-26-2026-1018-pm-5','','','2026-10-26 22:18:29','2026-10-26 22:18:29','',0,'https://store.example.test/?post_type=shop_order&#038;p=29',0,'shop_order','',3),(30,1,'2026-09-06 14:00:00','2026-09-06 14:00:00','','Order &ndash; September 6, 2026 @ 02:00 PM','','wc-refunded','open','closed','wc_order_sgjUAJZF0bmoL','order-oct-26-2026-1018-pm-6','','','2026-10-26 22:18:29','2026-10-26 22:18:29','',0,'https://store.example.test/?post_type=shop_order&#038;p=30',0,'shop_order','',5),(31,1,'2026-10-26 22:18:29','2026-10-26 22:18:29','','Refund &ndash; Oct 26, 2026 @ 10:18 PM','','wc-completed','closed','closed','wc_order_T2cYn9pHeMEhH','refund-oct-26-2026-1018-pm','','','2026-10-26 22:18:29','2026-10-26 22:18:29','',30,'https://store.example.test/?post_type=shop_order_refund&p=31',0,'shop_order_refund','',0),(32,1,'2026-09-07 15:00:00','2026-09-07 15:00:00','','Order &ndash; September 7, 2026 @ 03:00 PM','','wc-cancelled','open','closed','wc_order_Wa8V1NigO1VT7','order-oct-26-2026-1018-pm-7','','','2026-10-26 22:18:30','2026-10-26 22:18:30','',0,'https://store.example.test/?post_type=shop_order&#038;p=32',0,'shop_order','',2),(33,1,'2026-09-08 16:00:00','2026-09-08 16:00:00','','Order &ndash; September 8, 2026 @ 04:00 PM','','wc-completed','open','closed','wc_order_l5kPDnwghhvHh','order-oct-26-2026-1018-pm-8','','','2026-10-26 22:18:31','2026-10-26 22:18:31','',0,'https://store.example.test/?post_type=shop_order&#038;p=33',0,'shop_order','',4),(34,1,'2026-10-26 22:18:30','2026-10-26 22:18:30','','Refund &ndash; Oct 26, 2026 @ 10:18 PM','','wc-completed','closed','closed','wc_order_6jWJpyAsQDLhj','refund-oct-26-2026-1018-pm-2','','','2026-10-26 22:18:30','2026-10-26 22:18:30','',33,'https://store.example.test/?post_type=shop_order_refund&p=34',0,'shop_order_refund','',0),(35,1,'2026-09-09 17:00:00','2026-09-09 17:00:00','','Order &ndash; September 9, 2026 @ 05:00 PM','','wc-completed','open','closed','wc_order_0HdMT6xawLbwG','order-oct-26-2026-1018-pm-9','','','2026-10-26 22:18:31','2026-10-26 22:18:31','',0,'https://store.example.test/?post_type=shop_order&#038;p=35',0,'shop_order','',3),(36,1,'2026-09-10 18:00:00','2026-09-10 18:00:00','','Order &ndash; September 10, 2026 @ 06:00 PM','','wc-pending','open','closed','wc_order_iYLq5zSOIZfun','order-oct-26-2026-1018-pm-10','','','2026-10-26 22:18:31','2026-10-26 22:18:31','',0,'https://store.example.test/?post_type=shop_order&#038;p=36',0,'shop_order','',0),(37,1,'2026-09-11 19:00:00','2026-09-11 19:00:00','','Order &ndash; September 11, 2026 @ 07:00 PM','','wc-failed','open','closed','wc_order_qkgrkHPTzd16Q','order-oct-26-2026-1018-pm-11','','','2026-10-26 22:18:32','2026-10-26 22:18:32','',0,'https://store.example.test/?post_type=shop_order&#038;p=37',0,'shop_order','',3),(38,1,'2026-09-12 20:00:00','2026-09-12 20:00:00','','Order &ndash; September 12, 2026 @ 08:00 PM','','wc-completed','open','closed','wc_order_DuiBA7F2nkEaa','order-oct-26-2026-1018-pm-12','','','2026-10-26 22:18:33','2026-10-26 22:18:33','',0,'https://store.example.test/?post_type=shop_order&#038;p=38',0,'shop_order','',3);
/*!40000 ALTER TABLE `wp_posts` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_term_relationships`
--

DROP TABLE IF EXISTS `wp_term_relationships`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_term_relationships` (
  `object_id` bigint unsigned NOT NULL DEFAULT '0',
  `term_taxonomy_id` bigint unsigned NOT NULL DEFAULT '0',
  `term_order` int NOT NULL DEFAULT '0',
  PRIMARY KEY (`object_id`,`term_taxonomy_id`),
  KEY `term_taxonomy_id` (`term_taxonomy_id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_term_relationships`
--

LOCK TABLES `wp_term_relationships` WRITE;
/*!40000 ALTER TABLE `wp_term_relationships` DISABLE KEYS */;
INSERT INTO `wp_term_relationships` VALUES (1,1,0),(10,2,0),(10,15,0),(11,2,0),(11,15,0),(12,2,0),(12,15,0),(13,2,0),(13,15,0),(14,2,0),(14,15,0),(15,4,0),(15,15,0),(15,16,0),(15,17,0),(15,18,0);
/*!40000 ALTER TABLE `wp_term_relationships` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_term_taxonomy`
--

DROP TABLE IF EXISTS `wp_term_taxonomy`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_term_taxonomy` (
  `term_taxonomy_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `term_id` bigint unsigned NOT NULL DEFAULT '0',
  `taxonomy` varchar(32) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `description` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `parent` bigint unsigned NOT NULL DEFAULT '0',
  `count` bigint NOT NULL DEFAULT '0',
  PRIMARY KEY (`term_taxonomy_id`),
  UNIQUE KEY `term_id_taxonomy` (`term_id`,`taxonomy`),
  KEY `taxonomy` (`taxonomy`)
) ENGINE=InnoDB AUTO_INCREMENT=19 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_term_taxonomy`
--

LOCK TABLES `wp_term_taxonomy` WRITE;
/*!40000 ALTER TABLE `wp_term_taxonomy` DISABLE KEYS */;
INSERT INTO `wp_term_taxonomy` VALUES (1,1,'category','',0,1),(2,2,'product_type','',0,5),(3,3,'product_type','',0,0),(4,4,'product_type','',0,1),(5,5,'product_type','',0,0),(6,6,'product_visibility','',0,0),(7,7,'product_visibility','',0,0),(8,8,'product_visibility','',0,0),(9,9,'product_visibility','',0,0),(10,10,'product_visibility','',0,0),(11,11,'product_visibility','',0,0),(12,12,'product_visibility','',0,0),(13,13,'product_visibility','',0,0),(14,14,'product_visibility','',0,0),(15,15,'product_cat','',0,6),(16,16,'pa_size','',0,1),(17,17,'pa_size','',0,1),(18,18,'pa_size','',0,1);
/*!40000 ALTER TABLE `wp_term_taxonomy` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_termmeta`
--

DROP TABLE IF EXISTS `wp_termmeta`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_termmeta` (
  `meta_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `term_id` bigint unsigned NOT NULL DEFAULT '0',
  `meta_key` varchar(255) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `meta_value` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci,
  PRIMARY KEY (`meta_id`),
  KEY `term_id` (`term_id`),
  KEY `meta_key` (`meta_key`(191))
) ENGINE=InnoDB AUTO_INCREMENT=2 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_termmeta`
--

LOCK TABLES `wp_termmeta` WRITE;
/*!40000 ALTER TABLE `wp_termmeta` DISABLE KEYS */;
INSERT INTO `wp_termmeta` VALUES (1,15,'product_count_product_cat','6');
/*!40000 ALTER TABLE `wp_termmeta` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_terms`
--

DROP TABLE IF EXISTS `wp_terms`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_terms` (
  `term_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `name` varchar(200) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `slug` varchar(200) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `term_group` bigint NOT NULL DEFAULT '0',
  PRIMARY KEY (`term_id`),
  KEY `slug` (`slug`(191)),
  KEY `name` (`name`(191))
) ENGINE=InnoDB AUTO_INCREMENT=19 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_terms`
--

LOCK TABLES `wp_terms` WRITE;
/*!40000 ALTER TABLE `wp_terms` DISABLE KEYS */;
INSERT INTO `wp_terms` VALUES (1,'Uncategorized','uncategorized',0),(2,'simple','simple',0),(3,'grouped','grouped',0),(4,'variable','variable',0),(5,'external','external',0),(6,'exclude-from-search','exclude-from-search',0),(7,'exclude-from-catalog','exclude-from-catalog',0),(8,'featured','featured',0),(9,'outofstock','outofstock',0),(10,'rated-1','rated-1',0),(11,'rated-2','rated-2',0),(12,'rated-3','rated-3',0),(13,'rated-4','rated-4',0),(14,'rated-5','rated-5',0),(15,'Uncategorized','uncategorized',0),(16,'S','s',0),(17,'M','m',0),(18,'L','l',0);
/*!40000 ALTER TABLE `wp_terms` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_usermeta`
--

DROP TABLE IF EXISTS `wp_usermeta`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_usermeta` (
  `umeta_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `user_id` bigint unsigned NOT NULL DEFAULT '0',
  `meta_key` varchar(255) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `meta_value` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci,
  PRIMARY KEY (`umeta_id`),
  KEY `user_id` (`user_id`),
  KEY `meta_key` (`meta_key`(191))
) ENGINE=InnoDB AUTO_INCREMENT=82 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_usermeta`
--

LOCK TABLES `wp_usermeta` WRITE;
/*!40000 ALTER TABLE `wp_usermeta` DISABLE KEYS */;
INSERT INTO `wp_usermeta` VALUES (1,1,'nickname','admin'),(2,1,'first_name',''),(3,1,'last_name',''),(4,1,'description',''),(5,1,'rich_editing','true'),(6,1,'syntax_highlighting','true'),(7,1,'infinite_scrolling','true'),(8,1,'comment_shortcuts','false'),(9,1,'admin_color','modern'),(10,1,'use_ssl','0'),(11,1,'show_admin_bar_front','true'),(12,1,'locale',''),(13,1,'wp_capabilities','a:1:{s:13:\"administrator\";b:1;}'),(14,1,'wp_user_level','10'),(15,1,'dismissed_wp_pointers',''),(16,1,'show_welcome_panel','1'),(17,2,'nickname','ada'),(18,2,'first_name','Ada'),(19,2,'last_name','Lovelace'),(20,2,'description',''),(21,2,'rich_editing','true'),(22,2,'syntax_highlighting','true'),(23,2,'infinite_scrolling','true'),(24,2,'comment_shortcuts','false'),(25,2,'admin_color','modern'),(26,2,'use_ssl','0'),(27,2,'show_admin_bar_front','true'),(28,2,'locale',''),(29,2,'wp_capabilities','a:1:{s:8:\"customer\";b:1;}'),(30,2,'wp_user_level','0'),(31,2,'dismissed_wp_pointers',''),(32,2,'last_update','1793053106'),(33,2,'billing_first_name','Ada'),(34,2,'billing_last_name','Lovelace'),(35,2,'billing_address_1','1 Harbour St'),(36,2,'billing_city','Brisbane'),(37,2,'billing_state','QLD'),(38,2,'billing_postcode','4000'),(39,2,'billing_country','AU'),(40,2,'billing_email','ada@example.test'),(41,2,'shipping_first_name','Ada'),(42,2,'shipping_last_name','Lovelace'),(43,2,'shipping_address_1','1 Harbour St'),(44,2,'shipping_city','Brisbane'),(45,2,'shipping_state','QLD'),(46,2,'shipping_postcode','4000'),(47,2,'shipping_country','AU'),(48,3,'nickname','grace'),(49,3,'first_name','Grace'),(50,3,'last_name','Hopper'),(51,3,'description',''),(52,3,'rich_editing','true'),(53,3,'syntax_highlighting','true'),(54,3,'infinite_scrolling','true'),(55,3,'comment_shortcuts','false'),(56,3,'admin_color','modern'),(57,3,'use_ssl','0'),(58,3,'show_admin_bar_front','true'),(59,3,'locale',''),(60,3,'wp_capabilities','a:1:{s:8:\"customer\";b:1;}'),(61,3,'wp_user_level','0'),(62,3,'dismissed_wp_pointers',''),(63,3,'last_update','1793053106'),(64,3,'billing_first_name','Grace'),(65,3,'billing_last_name','Hopper'),(66,3,'billing_address_1','1 Harbour St'),(67,3,'billing_city','Brisbane'),(68,3,'billing_state','QLD'),(69,3,'billing_postcode','4000'),(70,3,'billing_country','AU'),(71,3,'billing_email','grace@example.test'),(72,3,'shipping_first_name','Grace'),(73,3,'shipping_last_name','Hopper'),(74,3,'shipping_address_1','1 Harbour St'),(75,3,'shipping_city','Brisbane'),(76,3,'shipping_state','QLD'),(77,3,'shipping_postcode','4000'),(78,3,'shipping_country','AU'),(79,2,'wc_last_active','1793053106'),(80,2,'paying_customer','1'),(81,3,'wc_last_active','1793053107');
/*!40000 ALTER TABLE `wp_usermeta` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_users`
--

DROP TABLE IF EXISTS `wp_users`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_users` (
  `ID` bigint unsigned NOT NULL AUTO_INCREMENT,
  `user_login` varchar(60) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `user_pass` varchar(255) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `user_nicename` varchar(50) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `user_email` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `user_url` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `user_registered` datetime NOT NULL DEFAULT '0000-00-00 00:00:00',
  `user_activation_key` varchar(255) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `user_status` int NOT NULL DEFAULT '0',
  `display_name` varchar(250) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  PRIMARY KEY (`ID`),
  KEY `user_login_key` (`user_login`),
  KEY `user_nicename` (`user_nicename`),
  KEY `user_email` (`user_email`)
) ENGINE=InnoDB AUTO_INCREMENT=4 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_users`
--

LOCK TABLES `wp_users` WRITE;
/*!40000 ALTER TABLE `wp_users` DISABLE KEYS */;
INSERT INTO `wp_users` VALUES (1,'admin','$wp$2y$10$/JF4a75HzZfJrl1UoZge3efhRTd90eaOs7IpMfTT/VVqqBD1tWaEC','admin','admin@example.test','https://store.example.test','2026-10-26 22:17:31','',0,'admin'),(2,'ada','$wp$2y$10$sQAJBaizCLQtk8vSckp6seiskSwqxQxreGNAYM8BDKqo.og20K87S','ada','ada@example.test','','2026-10-26 22:18:25','1793053105:$generic$X1VCOefZ73EzcuehXPAxFkrha__LjXUKUNiyqO9t',0,'ada'),(3,'grace','$wp$2y$10$zy.637XwhPpqOu7SZjGl/.PNIqNh/JyBc0oY4CfTFc5Iq86nTeDLe','grace','grace@example.test','','2026-10-26 22:18:26','1793053106:$generic$OMT6YmvpJG4NrIZNq8KqMr8FaBKkQFzB3iCMYQ5r',0,'grace');
/*!40000 ALTER TABLE `wp_users` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_wc_category_lookup`
--

DROP TABLE IF EXISTS `wp_wc_category_lookup`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_wc_category_lookup` (
  `category_tree_id` bigint unsigned NOT NULL,
  `category_id` bigint unsigned NOT NULL,
  PRIMARY KEY (`category_tree_id`,`category_id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_wc_category_lookup`
--

LOCK TABLES `wp_wc_category_lookup` WRITE;
/*!40000 ALTER TABLE `wp_wc_category_lookup` DISABLE KEYS */;
/*!40000 ALTER TABLE `wp_wc_category_lookup` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_wc_customer_lookup`
--

DROP TABLE IF EXISTS `wp_wc_customer_lookup`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_wc_customer_lookup` (
  `customer_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `user_id` bigint unsigned DEFAULT NULL,
  `username` varchar(60) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `first_name` varchar(255) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `last_name` varchar(255) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `email` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `date_last_active` timestamp NULL DEFAULT NULL,
  `date_registered` timestamp NULL DEFAULT NULL,
  `country` char(2) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `postcode` varchar(20) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `city` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `state` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `billing_phone` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `shipping_phone` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  PRIMARY KEY (`customer_id`),
  UNIQUE KEY `user_id` (`user_id`),
  KEY `email` (`email`)
) ENGINE=InnoDB AUTO_INCREMENT=3 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_wc_customer_lookup`
--

LOCK TABLES `wp_wc_customer_lookup` WRITE;
/*!40000 ALTER TABLE `wp_wc_customer_lookup` DISABLE KEYS */;
INSERT INTO `wp_wc_customer_lookup` VALUES (1,2,'ada','Ada','Lovelace','ada@example.test','2026-10-26 22:18:26','2026-10-26 22:18:25','AU','4000','Brisbane','QLD','',''),(2,3,'grace','Grace','Hopper','grace@example.test','2026-10-26 22:18:27','2026-10-26 22:18:26','AU','4000','Brisbane','QLD','','');
/*!40000 ALTER TABLE `wp_wc_customer_lookup` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_wc_download_log`
--

DROP TABLE IF EXISTS `wp_wc_download_log`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_wc_download_log` (
  `download_log_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `timestamp` datetime NOT NULL,
  `permission_id` bigint unsigned NOT NULL,
  `user_id` bigint unsigned DEFAULT NULL,
  `user_ip_address` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci DEFAULT '',
  PRIMARY KEY (`download_log_id`),
  KEY `permission_id` (`permission_id`),
  KEY `timestamp` (`timestamp`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_wc_download_log`
--

LOCK TABLES `wp_wc_download_log` WRITE;
/*!40000 ALTER TABLE `wp_wc_download_log` DISABLE KEYS */;
/*!40000 ALTER TABLE `wp_wc_download_log` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_wc_order_addresses`
--

DROP TABLE IF EXISTS `wp_wc_order_addresses`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_wc_order_addresses` (
  `id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `order_id` bigint unsigned NOT NULL,
  `address_type` varchar(20) COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `first_name` text COLLATE utf8mb4_unicode_520_ci,
  `last_name` text COLLATE utf8mb4_unicode_520_ci,
  `company` text COLLATE utf8mb4_unicode_520_ci,
  `address_1` text COLLATE utf8mb4_unicode_520_ci,
  `address_2` text COLLATE utf8mb4_unicode_520_ci,
  `city` text COLLATE utf8mb4_unicode_520_ci,
  `state` text COLLATE utf8mb4_unicode_520_ci,
  `postcode` text COLLATE utf8mb4_unicode_520_ci,
  `country` text COLLATE utf8mb4_unicode_520_ci,
  `email` varchar(320) COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `phone` varchar(100) COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `address_type_order_id` (`address_type`,`order_id`),
  KEY `order_id` (`order_id`),
  KEY `email` (`email`(191)),
  KEY `phone` (`phone`)
) ENGINE=InnoDB AUTO_INCREMENT=25 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_wc_order_addresses`
--

LOCK TABLES `wp_wc_order_addresses` WRITE;
/*!40000 ALTER TABLE `wp_wc_order_addresses` DISABLE KEYS */;
INSERT INTO `wp_wc_order_addresses` VALUES (1,25,'billing','Ada','Lovelace',NULL,'1 Harbour St',NULL,'Brisbane','QLD','4000','AU','ada@example.test','0400000000'),(2,25,'shipping','Ada','Lovelace',NULL,'1 Harbour St',NULL,'Brisbane','QLD','4000','AU',NULL,'0400000000'),(3,26,'billing','Ada','Lovelace',NULL,'1 Harbour St',NULL,'Brisbane','QLD','4000','AU','ada@example.test','0400000000'),(4,26,'shipping','Ada','Lovelace',NULL,'1 Harbour St',NULL,'Brisbane','QLD','4000','AU',NULL,'0400000000'),(5,27,'billing','Grace','Hopper',NULL,'2 Bay Rd',NULL,'Los Angeles','CA','90210','US','grace@example.test',NULL),(6,27,'shipping','Grace','Hopper',NULL,'2 Bay Rd',NULL,'Los Angeles','CA','90210','US',NULL,NULL),(7,28,'billing','Kiri','Guest',NULL,'3 Quay St',NULL,'Wellington',NULL,'6011','NZ','kiri@example.test',NULL),(8,28,'shipping','Kiri','Guest',NULL,'3 Quay St',NULL,'Wellington',NULL,'6011','NZ',NULL,NULL),(9,29,'billing','Grace','Hopper',NULL,'2 Bay Rd',NULL,'Los Angeles','CA','90210','US','grace@example.test',NULL),(10,29,'shipping','Grace','Hopper',NULL,'2 Bay Rd',NULL,'Los Angeles','CA','90210','US',NULL,NULL),(11,30,'billing','Ada','Lovelace',NULL,'1 Harbour St',NULL,'Brisbane','QLD','4000','AU','ada@example.test','0400000000'),(12,30,'shipping','Ada','Lovelace',NULL,'1 Harbour St',NULL,'Brisbane','QLD','4000','AU',NULL,'0400000000'),(13,32,'billing','Ada','Lovelace',NULL,'1 Harbour St',NULL,'Brisbane','QLD','4000','AU','ada@example.test','0400000000'),(14,32,'shipping','Ada','Lovelace',NULL,'1 Harbour St',NULL,'Brisbane','QLD','4000','AU',NULL,'0400000000'),(15,33,'billing','Ada','Lovelace',NULL,'1 Harbour St',NULL,'Brisbane','QLD','4000','AU','ada@example.test','0400000000'),(16,33,'shipping','Ada','Lovelace',NULL,'1 Harbour St',NULL,'Brisbane','QLD','4000','AU',NULL,'0400000000'),(17,35,'billing','Grace','Hopper',NULL,'2 Bay Rd',NULL,'Los Angeles','CA','90210','US','grace@example.test',NULL),(18,35,'shipping','Grace','Hopper',NULL,'2 Bay Rd',NULL,'Los Angeles','CA','90210','US',NULL,NULL),(19,36,'billing','Grace','Hopper',NULL,'2 Bay Rd',NULL,'Los Angeles','CA','90210','US','grace@example.test',NULL),(20,36,'shipping','Grace','Hopper',NULL,'2 Bay Rd',NULL,'Los Angeles','CA','90210','US',NULL,NULL),(21,37,'billing','Kiri','Guest',NULL,'3 Quay St',NULL,'Wellington',NULL,'6011','NZ','kiri@example.test',NULL),(22,37,'shipping','Kiri','Guest',NULL,'3 Quay St',NULL,'Wellington',NULL,'6011','NZ',NULL,NULL),(23,38,'billing','Ada','Lovelace',NULL,'1 Harbour St',NULL,'Brisbane','QLD','4000','AU','ada@example.test','0400000000'),(24,38,'shipping','Ada','Lovelace',NULL,'1 Harbour St',NULL,'Brisbane','QLD','4000','AU',NULL,'0400000000');
/*!40000 ALTER TABLE `wp_wc_order_addresses` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_wc_order_coupon_lookup`
--

DROP TABLE IF EXISTS `wp_wc_order_coupon_lookup`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_wc_order_coupon_lookup` (
  `order_id` bigint unsigned NOT NULL,
  `coupon_id` bigint NOT NULL,
  `date_created` datetime NOT NULL DEFAULT '0000-00-00 00:00:00',
  `discount_amount` double NOT NULL DEFAULT '0',
  PRIMARY KEY (`order_id`,`coupon_id`),
  KEY `coupon_id` (`coupon_id`),
  KEY `date_created` (`date_created`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_wc_order_coupon_lookup`
--

LOCK TABLES `wp_wc_order_coupon_lookup` WRITE;
/*!40000 ALTER TABLE `wp_wc_order_coupon_lookup` DISABLE KEYS */;
/*!40000 ALTER TABLE `wp_wc_order_coupon_lookup` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_wc_order_operational_data`
--

DROP TABLE IF EXISTS `wp_wc_order_operational_data`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_wc_order_operational_data` (
  `id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `order_id` bigint unsigned DEFAULT NULL,
  `created_via` varchar(100) COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `woocommerce_version` varchar(20) COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `prices_include_tax` tinyint(1) DEFAULT NULL,
  `coupon_usages_are_counted` tinyint(1) DEFAULT NULL,
  `download_permission_granted` tinyint(1) DEFAULT NULL,
  `cart_hash` varchar(100) COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `new_order_email_sent` tinyint(1) DEFAULT NULL,
  `order_key` varchar(100) COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `order_stock_reduced` tinyint(1) DEFAULT NULL,
  `date_paid_gmt` datetime DEFAULT NULL,
  `date_completed_gmt` datetime DEFAULT NULL,
  `shipping_tax_amount` decimal(26,8) DEFAULT NULL,
  `shipping_total_amount` decimal(26,8) DEFAULT NULL,
  `discount_tax_amount` decimal(26,8) DEFAULT NULL,
  `discount_total_amount` decimal(26,8) DEFAULT NULL,
  `recorded_sales` tinyint(1) DEFAULT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `order_id` (`order_id`),
  KEY `order_key` (`order_key`)
) ENGINE=InnoDB AUTO_INCREMENT=91 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_wc_order_operational_data`
--

LOCK TABLES `wp_wc_order_operational_data` WRITE;
/*!40000 ALTER TABLE `wp_wc_order_operational_data` DISABLE KEYS */;
INSERT INTO `wp_wc_order_operational_data` VALUES (1,25,'checkout','11.2.1',0,1,1,'',0,'wc_order_d6HevkRBP4HKT',1,'2026-09-01 09:00:00','2026-10-26 22:18:09',1.00000000,10.00000000,0.00000000,0.00000000,1),(9,26,'checkout','11.2.1',0,1,1,'',0,'wc_order_eMzBfIB8aQY34',1,'2026-09-02 10:30:00','2026-10-26 22:18:10',0.00000000,0.00000000,1.49000000,14.90000000,1),(18,27,'checkout','11.2.1',0,1,1,'',0,'wc_order_UMaO8YEPVouDD',1,'2026-09-03 11:00:00',NULL,1.09000000,15.00000000,0.00000000,0.00000000,1),(26,28,'checkout','11.2.1',0,1,1,'',0,'wc_order_cfTiCMMBBoMWd',1,'2026-09-04 12:15:00','2026-10-26 22:18:11',0.00000000,25.00000000,0.00000000,0.00000000,1),(34,29,'checkout','11.2.1',0,1,0,'',0,'wc_order_BNEgjGwaSbIdl',1,NULL,NULL,1.09000000,15.00000000,0.21000000,5.00000000,1),(41,30,'checkout','11.2.1',0,1,1,'',0,'wc_order_YaV2kHd9rBAco',1,'2026-09-06 14:00:00','2026-10-26 22:18:12',1.00000000,10.00000000,0.80000000,8.00000000,1),(50,31,NULL,'11.2.1',0,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,0.00000000,0.00000000,0.00000000,0.00000000,NULL),(52,32,'checkout','11.2.1',0,0,0,'',0,'wc_order_MBOcU7bd3WdZM',0,NULL,NULL,1.00000000,10.00000000,0.00000000,0.00000000,0),(55,33,'checkout','11.2.1',0,1,1,'',0,'wc_order_GQqnge7xU6eT3',1,'2026-09-08 16:00:00','2026-10-26 22:18:13',0.00000000,0.00000000,0.00000000,0.00000000,1),(63,34,NULL,'11.2.1',0,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,0.00000000,0.00000000,0.00000000,0.00000000,NULL),(65,35,'checkout','11.2.1',0,1,1,'',0,'wc_order_37TgN3oUc1pof',1,'2026-09-09 17:00:00','2026-10-26 22:18:14',0.00000000,0.00000000,0.00000000,0.00000000,1),(73,36,'checkout','11.2.1',0,1,0,'',0,'wc_order_1czN9dy0yZJHL',0,NULL,NULL,1.09000000,15.00000000,0.73000000,8.80000000,0),(78,37,'checkout','11.2.1',0,0,0,'',0,'wc_order_j13GbnKkxYepl',0,NULL,NULL,0.00000000,25.00000000,0.00000000,0.00000000,0),(81,38,'checkout','11.2.1',0,1,1,'',0,'wc_order_t7gU0EO88WcXL',1,'2026-09-12 20:00:00','2026-10-26 22:18:15',1.00000000,10.00000000,1.42000000,16.33000000,1);
/*!40000 ALTER TABLE `wp_wc_order_operational_data` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_wc_order_product_lookup`
--

DROP TABLE IF EXISTS `wp_wc_order_product_lookup`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_wc_order_product_lookup` (
  `order_item_id` bigint unsigned NOT NULL,
  `order_id` bigint unsigned NOT NULL,
  `product_id` bigint unsigned NOT NULL,
  `variation_id` bigint unsigned NOT NULL,
  `customer_id` bigint unsigned DEFAULT NULL,
  `date_created` datetime NOT NULL DEFAULT CURRENT_TIMESTAMP,
  `product_qty` int NOT NULL,
  `product_net_revenue` double NOT NULL DEFAULT '0',
  `product_gross_revenue` double NOT NULL DEFAULT '0',
  `coupon_amount` double NOT NULL DEFAULT '0',
  `tax_amount` double NOT NULL DEFAULT '0',
  `shipping_amount` double NOT NULL DEFAULT '0',
  `shipping_tax_amount` double NOT NULL DEFAULT '0',
  PRIMARY KEY (`order_item_id`,`order_id`),
  KEY `order_id` (`order_id`),
  KEY `product_id` (`product_id`),
  KEY `customer_id` (`customer_id`),
  KEY `date_created` (`date_created`),
  KEY `customer_product_date` (`customer_id`,`product_id`,`date_created`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_wc_order_product_lookup`
--

LOCK TABLES `wp_wc_order_product_lookup` WRITE;
/*!40000 ALTER TABLE `wp_wc_order_product_lookup` DISABLE KEYS */;
/*!40000 ALTER TABLE `wp_wc_order_product_lookup` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_wc_order_stats`
--

DROP TABLE IF EXISTS `wp_wc_order_stats`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_wc_order_stats` (
  `order_id` bigint unsigned NOT NULL,
  `parent_id` bigint unsigned NOT NULL DEFAULT '0',
  `date_created` datetime NOT NULL DEFAULT '0000-00-00 00:00:00',
  `date_created_gmt` datetime NOT NULL DEFAULT '0000-00-00 00:00:00',
  `date_paid` datetime DEFAULT '0000-00-00 00:00:00',
  `date_completed` datetime DEFAULT '0000-00-00 00:00:00',
  `num_items_sold` int NOT NULL DEFAULT '0',
  `total_sales` double NOT NULL DEFAULT '0',
  `tax_total` double NOT NULL DEFAULT '0',
  `shipping_total` double NOT NULL DEFAULT '0',
  `net_total` double NOT NULL DEFAULT '0',
  `returning_customer` tinyint(1) DEFAULT NULL,
  `status` varchar(20) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `customer_id` bigint unsigned NOT NULL,
  PRIMARY KEY (`order_id`),
  KEY `date_created` (`date_created`),
  KEY `customer_id` (`customer_id`),
  KEY `status` (`status`),
  KEY `idx_date_paid_status_parent` (`date_paid`,`status`,`parent_id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_wc_order_stats`
--

LOCK TABLES `wp_wc_order_stats` WRITE;
/*!40000 ALTER TABLE `wp_wc_order_stats` DISABLE KEYS */;
/*!40000 ALTER TABLE `wp_wc_order_stats` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_wc_order_tax_lookup`
--

DROP TABLE IF EXISTS `wp_wc_order_tax_lookup`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_wc_order_tax_lookup` (
  `order_id` bigint unsigned NOT NULL,
  `tax_rate_id` bigint unsigned NOT NULL,
  `order_item_id` bigint unsigned NOT NULL DEFAULT '0',
  `date_created` datetime NOT NULL DEFAULT '0000-00-00 00:00:00',
  `shipping_tax` double NOT NULL DEFAULT '0',
  `order_tax` double NOT NULL DEFAULT '0',
  `total_tax` double NOT NULL DEFAULT '0',
  `taxable_amount` double NOT NULL DEFAULT '0',
  PRIMARY KEY (`order_id`,`tax_rate_id`,`order_item_id`),
  KEY `tax_rate_id` (`tax_rate_id`),
  KEY `date_created` (`date_created`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_wc_order_tax_lookup`
--

LOCK TABLES `wp_wc_order_tax_lookup` WRITE;
/*!40000 ALTER TABLE `wp_wc_order_tax_lookup` DISABLE KEYS */;
/*!40000 ALTER TABLE `wp_wc_order_tax_lookup` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_wc_orders`
--

DROP TABLE IF EXISTS `wp_wc_orders`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_wc_orders` (
  `id` bigint unsigned NOT NULL,
  `status` varchar(20) COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `currency` varchar(10) COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `type` varchar(20) COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `tax_amount` decimal(26,8) DEFAULT NULL,
  `total_amount` decimal(26,8) DEFAULT NULL,
  `customer_id` bigint unsigned DEFAULT NULL,
  `billing_email` varchar(320) COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `date_created_gmt` datetime DEFAULT NULL,
  `date_updated_gmt` datetime DEFAULT NULL,
  `parent_order_id` bigint unsigned DEFAULT NULL,
  `payment_method` varchar(100) COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `payment_method_title` text COLLATE utf8mb4_unicode_520_ci,
  `transaction_id` varchar(100) COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `ip_address` varchar(100) COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `user_agent` text COLLATE utf8mb4_unicode_520_ci,
  `customer_note` text COLLATE utf8mb4_unicode_520_ci,
  PRIMARY KEY (`id`),
  KEY `status` (`status`),
  KEY `date_created` (`date_created_gmt`),
  KEY `customer_id_billing_email` (`customer_id`,`billing_email`(171)),
  KEY `customer_id_status` (`customer_id`,`status`),
  KEY `billing_email` (`billing_email`(191)),
  KEY `transaction_id` (`transaction_id`(20)),
  KEY `type_status_date` (`type`,`status`,`date_created_gmt`),
  KEY `parent_order_id` (`parent_order_id`),
  KEY `date_updated` (`date_updated_gmt`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_wc_orders`
--

LOCK TABLES `wp_wc_orders` WRITE;
/*!40000 ALTER TABLE `wp_wc_orders` DISABLE KEYS */;
INSERT INTO `wp_wc_orders` VALUES (25,'wc-completed','AUD','shop_order',6.19000000,79.09000000,2,'ada@example.test','2026-09-01 09:00:00','2026-10-26 22:18:09',0,'bacs','Direct bank transfer','fixture-1','127.0.0.1','WP CLI 2.12.0','Leave at the door, please.'),(26,'wc-completed','AUD','shop_order',13.41000000,147.51000000,2,'ada@example.test','2026-09-02 10:30:00','2026-10-26 22:18:10',0,'bacs','Direct bank transfer','fixture-2','127.0.0.1','WP CLI 2.12.0',''),(27,'wc-processing','AUD','shop_order',2.58000000,72.30000000,3,'grace@example.test','2026-09-03 11:00:00','2026-10-26 22:18:11',0,'bacs','Direct bank transfer','fixture-3','127.0.0.1','WP CLI 2.12.0',''),(28,'wc-completed','AUD','shop_order',0.00000000,80.00000000,0,'kiri@example.test','2026-09-04 12:15:00','2026-10-26 22:18:11',0,'bacs','Direct bank transfer','fixture-4','127.0.0.1','WP CLI 2.12.0',''),(29,'wc-on-hold','AUD','shop_order',1.46000000,82.50000000,3,'grace@example.test','2026-09-05 13:00:00','2026-10-26 22:18:12',0,'bacs','Direct bank transfer','fixture-5','127.0.0.1','WP CLI 2.12.0',''),(30,'wc-refunded','AUD','shop_order',9.20000000,112.20000000,2,'ada@example.test','2026-09-06 14:00:00','2026-10-26 22:18:12',0,'bacs','Direct bank transfer','fixture-6','127.0.0.1','WP CLI 2.12.0',''),(31,'wc-completed','AUD','shop_order_refund',0.00000000,-112.20000000,NULL,NULL,'2026-10-26 22:18:12','2026-10-26 22:18:12',30,NULL,NULL,NULL,NULL,NULL,NULL),(32,'wc-cancelled','AUD','shop_order',3.67000000,51.32000000,0,'ada@example.test','2026-09-07 15:00:00','2026-10-26 22:18:13',0,'bacs','Direct bank transfer','fixture-7','127.0.0.1','WP CLI 2.12.0',''),(33,'wc-completed','AUD','shop_order',15.55000000,177.54000000,2,'ada@example.test','2026-09-08 16:00:00','2026-10-26 22:18:14',0,'bacs','Direct bank transfer','fixture-8','127.0.0.1','WP CLI 2.12.0',''),(34,'wc-completed','AUD','shop_order_refund',0.00000000,-10.00000000,NULL,NULL,'2026-10-26 22:18:13','2026-10-26 22:18:13',33,NULL,NULL,NULL,NULL,NULL,NULL),(35,'wc-completed','AUD','shop_order',0.00000000,100.00000000,0,'grace@example.test','2026-09-09 17:00:00','2026-10-26 22:18:14',0,'bacs','Direct bank transfer','fixture-9','127.0.0.1','WP CLI 2.12.0',''),(36,'wc-pending','AUD','shop_order',2.93000000,54.22000000,3,'grace@example.test','2026-09-10 18:00:00','2026-10-26 22:18:14',0,'bacs','Direct bank transfer','fixture-10','127.0.0.1','WP CLI 2.12.0',''),(37,'wc-failed','AUD','shop_order',0.00000000,44.95000000,0,'kiri@example.test','2026-09-11 19:00:00','2026-10-26 22:18:15',0,'bacs','Direct bank transfer','fixture-11','127.0.0.1','WP CLI 2.12.0',''),(38,'wc-completed','AUD','shop_order',8.62000000,116.62000000,2,'ada@example.test','2026-09-12 20:00:00','2026-10-26 22:18:16',0,'bacs','Direct bank transfer','fixture-12','127.0.0.1','WP CLI 2.12.0','');
/*!40000 ALTER TABLE `wp_wc_orders` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_wc_orders_meta`
--

DROP TABLE IF EXISTS `wp_wc_orders_meta`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_wc_orders_meta` (
  `id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `order_id` bigint unsigned DEFAULT NULL,
  `meta_key` varchar(255) COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `meta_value` text COLLATE utf8mb4_unicode_520_ci,
  PRIMARY KEY (`id`),
  KEY `meta_key_value` (`meta_key`(50),`meta_value`(20)),
  KEY `order_id_meta_key_meta_value` (`order_id`,`meta_key`(100),`meta_value`(82))
) ENGINE=InnoDB AUTO_INCREMENT=35 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_wc_orders_meta`
--

LOCK TABLES `wp_wc_orders_meta` WRITE;
/*!40000 ALTER TABLE `wp_wc_orders_meta` DISABLE KEYS */;
INSERT INTO `wp_wc_orders_meta` VALUES (1,25,'_billing_address_index','Ada Lovelace  1 Harbour St  Brisbane QLD 4000 AU ada@example.test 0400000000'),(2,25,'_shipping_address_index','Ada Lovelace  1 Harbour St  Brisbane QLD 4000 AU 0400000000'),(3,26,'_billing_address_index','Ada Lovelace  1 Harbour St  Brisbane QLD 4000 AU ada@example.test 0400000000'),(4,26,'_shipping_address_index','Ada Lovelace  1 Harbour St  Brisbane QLD 4000 AU 0400000000'),(5,27,'_billing_address_index','Grace Hopper  2 Bay Rd  Los Angeles CA 90210 US grace@example.test '),(6,27,'_shipping_address_index','Grace Hopper  2 Bay Rd  Los Angeles CA 90210 US '),(7,28,'_billing_address_index','Kiri Guest  3 Quay St  Wellington  6011 NZ kiri@example.test '),(8,28,'_shipping_address_index','Kiri Guest  3 Quay St  Wellington  6011 NZ '),(9,29,'_billing_address_index','Grace Hopper  2 Bay Rd  Los Angeles CA 90210 US grace@example.test '),(10,29,'_shipping_address_index','Grace Hopper  2 Bay Rd  Los Angeles CA 90210 US '),(11,30,'_billing_address_index','Ada Lovelace  1 Harbour St  Brisbane QLD 4000 AU ada@example.test 0400000000'),(12,30,'_shipping_address_index','Ada Lovelace  1 Harbour St  Brisbane QLD 4000 AU 0400000000'),(13,31,'_refund_amount','112.20'),(14,31,'_refunded_by','0'),(15,31,'_refunded_payment',''),(16,31,'_refund_reason','fixture full refund'),(17,31,'_refund_type','full'),(18,32,'_billing_address_index','Ada Lovelace  1 Harbour St  Brisbane QLD 4000 AU ada@example.test 0400000000'),(19,32,'_shipping_address_index','Ada Lovelace  1 Harbour St  Brisbane QLD 4000 AU 0400000000'),(20,33,'_billing_address_index','Ada Lovelace  1 Harbour St  Brisbane QLD 4000 AU ada@example.test 0400000000'),(21,33,'_shipping_address_index','Ada Lovelace  1 Harbour St  Brisbane QLD 4000 AU 0400000000'),(22,34,'_refund_amount','10.00'),(23,34,'_refunded_by','0'),(24,34,'_refunded_payment',''),(25,34,'_refund_reason','fixture partial refund'),(26,34,'_refund_type','partial'),(27,35,'_billing_address_index','Grace Hopper  2 Bay Rd  Los Angeles CA 90210 US grace@example.test '),(28,35,'_shipping_address_index','Grace Hopper  2 Bay Rd  Los Angeles CA 90210 US '),(29,36,'_billing_address_index','Grace Hopper  2 Bay Rd  Los Angeles CA 90210 US grace@example.test '),(30,36,'_shipping_address_index','Grace Hopper  2 Bay Rd  Los Angeles CA 90210 US '),(31,37,'_billing_address_index','Kiri Guest  3 Quay St  Wellington  6011 NZ kiri@example.test '),(32,37,'_shipping_address_index','Kiri Guest  3 Quay St  Wellington  6011 NZ '),(33,38,'_billing_address_index','Ada Lovelace  1 Harbour St  Brisbane QLD 4000 AU ada@example.test 0400000000'),(34,38,'_shipping_address_index','Ada Lovelace  1 Harbour St  Brisbane QLD 4000 AU 0400000000');
/*!40000 ALTER TABLE `wp_wc_orders_meta` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_wc_product_attributes_lookup`
--

DROP TABLE IF EXISTS `wp_wc_product_attributes_lookup`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_wc_product_attributes_lookup` (
  `product_id` bigint NOT NULL,
  `product_or_parent_id` bigint NOT NULL,
  `taxonomy` varchar(32) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `term_id` bigint NOT NULL,
  `is_variation_attribute` tinyint(1) NOT NULL,
  `in_stock` tinyint(1) NOT NULL,
  PRIMARY KEY (`product_or_parent_id`,`term_id`,`product_id`,`taxonomy`),
  KEY `is_variation_attribute_term_id` (`is_variation_attribute`,`term_id`),
  KEY `taxonomy_term_id_in_stock_product_or_parent_id` (`taxonomy`,`term_id`,`in_stock`,`product_or_parent_id`),
  KEY `product_id` (`product_id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_wc_product_attributes_lookup`
--

LOCK TABLES `wp_wc_product_attributes_lookup` WRITE;
/*!40000 ALTER TABLE `wp_wc_product_attributes_lookup` DISABLE KEYS */;
/*!40000 ALTER TABLE `wp_wc_product_attributes_lookup` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_wc_product_download_directories`
--

DROP TABLE IF EXISTS `wp_wc_product_download_directories`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_wc_product_download_directories` (
  `url_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `url` varchar(256) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `enabled` tinyint(1) NOT NULL DEFAULT '0',
  PRIMARY KEY (`url_id`),
  KEY `url` (`url`(191))
) ENGINE=InnoDB AUTO_INCREMENT=3 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_wc_product_download_directories`
--

LOCK TABLES `wp_wc_product_download_directories` WRITE;
/*!40000 ALTER TABLE `wp_wc_product_download_directories` DISABLE KEYS */;
INSERT INTO `wp_wc_product_download_directories` VALUES (1,'file:///var/www/html/wp-content/uploads/woocommerce_uploads/',1),(2,'https://store.example.test/wp-content/uploads/woocommerce_uploads/',1);
/*!40000 ALTER TABLE `wp_wc_product_download_directories` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_wc_product_meta_lookup`
--

DROP TABLE IF EXISTS `wp_wc_product_meta_lookup`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_wc_product_meta_lookup` (
  `product_id` bigint NOT NULL,
  `sku` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci DEFAULT '',
  `global_unique_id` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci DEFAULT '',
  `virtual` tinyint(1) DEFAULT '0',
  `downloadable` tinyint(1) DEFAULT '0',
  `min_price` decimal(19,4) DEFAULT NULL,
  `max_price` decimal(19,4) DEFAULT NULL,
  `onsale` tinyint(1) DEFAULT '0',
  `stock_quantity` double DEFAULT NULL,
  `stock_status` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci DEFAULT 'instock',
  `rating_count` bigint DEFAULT '0',
  `average_rating` decimal(3,2) DEFAULT '0.00',
  `total_sales` bigint DEFAULT '0',
  `tax_status` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci DEFAULT 'taxable',
  `tax_class` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci DEFAULT '',
  PRIMARY KEY (`product_id`),
  KEY `virtual` (`virtual`),
  KEY `downloadable` (`downloadable`),
  KEY `stock_status` (`stock_status`),
  KEY `stock_quantity` (`stock_quantity`),
  KEY `onsale` (`onsale`),
  KEY `min_max_price` (`min_price`,`max_price`),
  KEY `sku` (`sku`(50)),
  KEY `global_unique_id` (`global_unique_id`(50))
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_wc_product_meta_lookup`
--

LOCK TABLES `wp_wc_product_meta_lookup` WRITE;
/*!40000 ALTER TABLE `wp_wc_product_meta_lookup` DISABLE KEYS */;
INSERT INTO `wp_wc_product_meta_lookup` VALUES (10,'MUG','',0,0,19.9500,19.9500,0,NULL,'instock',0,0.00,6,'taxable',''),(11,'BOOK','',0,0,12.9900,12.9900,0,NULL,'instock',0,0.00,6,'taxable','reduced-rate'),(12,'POSTER','',0,0,7.3300,7.3300,0,NULL,'instock',0,0.00,2,'taxable',''),(13,'LAMP','',0,0,149.0000,149.0000,0,NULL,'instock',0,0.00,2,'taxable',''),(14,'GIFT','',1,0,50.0000,50.0000,0,NULL,'instock',0,0.00,3,'none',''),(15,'TEE','',0,0,22.0000,27.5000,0,NULL,'instock',0,0.00,8,'taxable',''),(16,'TEE-S','',0,0,25.0000,25.0000,0,NULL,'instock',0,0.00,0,'taxable','parent'),(17,'TEE-M','',0,0,22.0000,22.0000,1,NULL,'instock',0,0.00,0,'taxable','parent'),(18,'TEE-L','',0,0,27.5000,27.5000,0,NULL,'instock',0,0.00,0,'taxable','parent');
/*!40000 ALTER TABLE `wp_wc_product_meta_lookup` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_wc_reserved_stock`
--

DROP TABLE IF EXISTS `wp_wc_reserved_stock`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_wc_reserved_stock` (
  `order_id` bigint NOT NULL,
  `product_id` bigint NOT NULL,
  `stock_quantity` double NOT NULL DEFAULT '0',
  `timestamp` datetime NOT NULL DEFAULT '0000-00-00 00:00:00',
  `expires` datetime NOT NULL DEFAULT '0000-00-00 00:00:00',
  PRIMARY KEY (`order_id`,`product_id`),
  KEY `product_id_expires` (`product_id`,`expires`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_wc_reserved_stock`
--

LOCK TABLES `wp_wc_reserved_stock` WRITE;
/*!40000 ALTER TABLE `wp_wc_reserved_stock` DISABLE KEYS */;
/*!40000 ALTER TABLE `wp_wc_reserved_stock` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_wc_stock_notificationmeta`
--

DROP TABLE IF EXISTS `wp_wc_stock_notificationmeta`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_wc_stock_notificationmeta` (
  `id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `notification_id` bigint unsigned NOT NULL,
  `meta_key` varchar(255) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `meta_value` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci,
  PRIMARY KEY (`id`),
  KEY `notification_id` (`notification_id`),
  KEY `meta_key` (`meta_key`(191))
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_wc_stock_notificationmeta`
--

LOCK TABLES `wp_wc_stock_notificationmeta` WRITE;
/*!40000 ALTER TABLE `wp_wc_stock_notificationmeta` DISABLE KEYS */;
/*!40000 ALTER TABLE `wp_wc_stock_notificationmeta` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_wc_stock_notifications`
--

DROP TABLE IF EXISTS `wp_wc_stock_notifications`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_wc_stock_notifications` (
  `id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `product_id` bigint unsigned NOT NULL,
  `user_id` bigint unsigned NOT NULL,
  `user_email` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `status` varchar(20) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT 'pending',
  `date_created_gmt` datetime DEFAULT NULL,
  `date_modified_gmt` datetime DEFAULT NULL,
  `date_confirmed_gmt` datetime DEFAULT NULL,
  `date_last_attempt_gmt` datetime DEFAULT NULL,
  `date_notified_gmt` datetime DEFAULT NULL,
  `date_cancelled_gmt` datetime DEFAULT NULL,
  `cancellation_source` varchar(30) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  PRIMARY KEY (`id`),
  KEY `product_status_attempt` (`product_id`,`status`,`date_last_attempt_gmt`,`id`),
  KEY `user_lookup` (`user_id`,`product_id`,`status`),
  KEY `email_lookup` (`user_email`,`product_id`,`status`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_wc_stock_notifications`
--

LOCK TABLES `wp_wc_stock_notifications` WRITE;
/*!40000 ALTER TABLE `wp_wc_stock_notifications` DISABLE KEYS */;
/*!40000 ALTER TABLE `wp_wc_stock_notifications` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_wc_tax_rate_classes`
--

DROP TABLE IF EXISTS `wp_wc_tax_rate_classes`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_wc_tax_rate_classes` (
  `tax_rate_class_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `name` varchar(200) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `slug` varchar(200) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  PRIMARY KEY (`tax_rate_class_id`),
  UNIQUE KEY `slug` (`slug`(191))
) ENGINE=InnoDB AUTO_INCREMENT=3 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_wc_tax_rate_classes`
--

LOCK TABLES `wp_wc_tax_rate_classes` WRITE;
/*!40000 ALTER TABLE `wp_wc_tax_rate_classes` DISABLE KEYS */;
INSERT INTO `wp_wc_tax_rate_classes` VALUES (1,'Reduced rate','reduced-rate'),(2,'Zero rate','zero-rate');
/*!40000 ALTER TABLE `wp_wc_tax_rate_classes` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_wc_webhooks`
--

DROP TABLE IF EXISTS `wp_wc_webhooks`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_wc_webhooks` (
  `webhook_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `status` varchar(200) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `name` text CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `user_id` bigint unsigned NOT NULL,
  `delivery_url` text CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `secret` text CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `topic` varchar(200) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `date_created` datetime NOT NULL DEFAULT '0000-00-00 00:00:00',
  `date_created_gmt` datetime NOT NULL DEFAULT '0000-00-00 00:00:00',
  `date_modified` datetime NOT NULL DEFAULT '0000-00-00 00:00:00',
  `date_modified_gmt` datetime NOT NULL DEFAULT '0000-00-00 00:00:00',
  `api_version` smallint NOT NULL,
  `failure_count` smallint NOT NULL DEFAULT '0',
  `pending_delivery` tinyint(1) NOT NULL DEFAULT '0',
  PRIMARY KEY (`webhook_id`),
  KEY `user_id` (`user_id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_wc_webhooks`
--

LOCK TABLES `wp_wc_webhooks` WRITE;
/*!40000 ALTER TABLE `wp_wc_webhooks` DISABLE KEYS */;
/*!40000 ALTER TABLE `wp_wc_webhooks` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_woocommerce_api_keys`
--

DROP TABLE IF EXISTS `wp_woocommerce_api_keys`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_woocommerce_api_keys` (
  `key_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `user_id` bigint unsigned NOT NULL,
  `description` varchar(200) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `permissions` varchar(10) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `consumer_key` char(64) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `consumer_secret` char(43) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `nonces` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci,
  `truncated_key` char(7) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `last_access` datetime DEFAULT NULL,
  PRIMARY KEY (`key_id`),
  KEY `consumer_key` (`consumer_key`),
  KEY `consumer_secret` (`consumer_secret`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_woocommerce_api_keys`
--

LOCK TABLES `wp_woocommerce_api_keys` WRITE;
/*!40000 ALTER TABLE `wp_woocommerce_api_keys` DISABLE KEYS */;
/*!40000 ALTER TABLE `wp_woocommerce_api_keys` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_woocommerce_attribute_taxonomies`
--

DROP TABLE IF EXISTS `wp_woocommerce_attribute_taxonomies`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_woocommerce_attribute_taxonomies` (
  `attribute_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `attribute_name` varchar(200) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `attribute_label` varchar(200) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `attribute_type` varchar(20) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `attribute_orderby` varchar(20) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `attribute_public` int NOT NULL DEFAULT '1',
  PRIMARY KEY (`attribute_id`),
  KEY `attribute_name` (`attribute_name`(20))
) ENGINE=InnoDB AUTO_INCREMENT=2 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_woocommerce_attribute_taxonomies`
--

LOCK TABLES `wp_woocommerce_attribute_taxonomies` WRITE;
/*!40000 ALTER TABLE `wp_woocommerce_attribute_taxonomies` DISABLE KEYS */;
INSERT INTO `wp_woocommerce_attribute_taxonomies` VALUES (1,'size','Size','select','menu_order',0);
/*!40000 ALTER TABLE `wp_woocommerce_attribute_taxonomies` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_woocommerce_downloadable_product_permissions`
--

DROP TABLE IF EXISTS `wp_woocommerce_downloadable_product_permissions`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_woocommerce_downloadable_product_permissions` (
  `permission_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `download_id` varchar(36) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `product_id` bigint unsigned NOT NULL,
  `order_id` bigint unsigned NOT NULL DEFAULT '0',
  `order_key` varchar(200) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `user_email` varchar(200) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `user_id` bigint unsigned DEFAULT NULL,
  `downloads_remaining` varchar(9) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `access_granted` datetime NOT NULL DEFAULT '0000-00-00 00:00:00',
  `access_expires` datetime DEFAULT NULL,
  `download_count` bigint unsigned NOT NULL DEFAULT '0',
  PRIMARY KEY (`permission_id`),
  KEY `download_order_key_product` (`product_id`,`order_id`,`order_key`(16),`download_id`),
  KEY `download_order_product` (`download_id`,`order_id`,`product_id`),
  KEY `order_id` (`order_id`),
  KEY `user_order_remaining_expires` (`user_id`,`order_id`,`downloads_remaining`,`access_expires`),
  KEY `idx_user_email` (`user_email`(100))
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_woocommerce_downloadable_product_permissions`
--

LOCK TABLES `wp_woocommerce_downloadable_product_permissions` WRITE;
/*!40000 ALTER TABLE `wp_woocommerce_downloadable_product_permissions` DISABLE KEYS */;
/*!40000 ALTER TABLE `wp_woocommerce_downloadable_product_permissions` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_woocommerce_order_itemmeta`
--

DROP TABLE IF EXISTS `wp_woocommerce_order_itemmeta`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_woocommerce_order_itemmeta` (
  `meta_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `order_item_id` bigint unsigned NOT NULL,
  `meta_key` varchar(255) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `meta_value` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci,
  PRIMARY KEY (`meta_id`),
  KEY `order_item_id` (`order_item_id`),
  KEY `meta_key` (`meta_key`(32))
) ENGINE=InnoDB AUTO_INCREMENT=331 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_woocommerce_order_itemmeta`
--

LOCK TABLES `wp_woocommerce_order_itemmeta` WRITE;
/*!40000 ALTER TABLE `wp_woocommerce_order_itemmeta` DISABLE KEYS */;
INSERT INTO `wp_woocommerce_order_itemmeta` VALUES (1,1,'_product_id','10'),(2,1,'_variation_id','0'),(3,1,'_qty','2'),(4,1,'_tax_class',''),(5,1,'_line_subtotal','39.9'),(6,1,'_line_subtotal_tax','3.99'),(7,1,'_line_total','39.9'),(8,1,'_line_tax','3.99'),(9,1,'_line_tax_data','a:2:{s:5:\"total\";a:1:{i:1;s:4:\"3.99\";}s:8:\"subtotal\";a:1:{i:1;s:4:\"3.99\";}}'),(10,2,'_product_id','15'),(11,2,'_variation_id','17'),(12,2,'_qty','1'),(13,2,'_tax_class',''),(14,2,'_line_subtotal','22'),(15,2,'_line_subtotal_tax','2.2'),(16,2,'_line_total','22'),(17,2,'_line_tax','2.2'),(18,2,'_line_tax_data','a:2:{s:5:\"total\";a:1:{i:1;s:3:\"2.2\";}s:8:\"subtotal\";a:1:{i:1;s:3:\"2.2\";}}'),(19,2,'pa_size','m'),(20,3,'method_id','flat_rate'),(21,3,'instance_id','1'),(22,3,'cost','10.00'),(23,3,'total_tax','1'),(24,3,'taxes','a:1:{s:5:\"total\";a:1:{i:1;s:1:\"1\";}}'),(25,4,'rate_id','1'),(26,4,'label','GST'),(27,4,'compound',''),(28,4,'tax_amount','6.19'),(29,4,'shipping_tax_amount','1'),(30,4,'rate_percent','10'),(31,5,'_product_id','13'),(32,5,'_variation_id','0'),(33,5,'_qty','1'),(34,5,'_tax_class',''),(35,5,'_line_subtotal','149'),(36,5,'_line_subtotal_tax','14.9'),(37,5,'_line_total','134.1'),(38,5,'_line_tax','13.41'),(39,5,'_line_tax_data','a:2:{s:5:\"total\";a:1:{i:1;s:5:\"13.41\";}s:8:\"subtotal\";a:1:{i:1;s:4:\"14.9\";}}'),(40,6,'method_id','free_shipping'),(41,6,'instance_id','2'),(42,6,'cost','0'),(43,6,'total_tax','0'),(44,6,'taxes','a:1:{s:5:\"total\";a:1:{i:1;s:1:\"0\";}}'),(45,7,'rate_id','1'),(46,7,'label','GST'),(47,7,'compound',''),(48,7,'tax_amount','13.41'),(49,7,'shipping_tax_amount','0'),(50,7,'rate_percent','10'),(51,8,'discount_amount','14.9'),(52,8,'discount_amount_tax','1.49'),(53,8,'coupon_info','[19,\"pct10\",\"percent\",10]'),(54,9,'_product_id','11'),(55,9,'_variation_id','0'),(56,9,'_qty','3'),(57,9,'_tax_class','reduced-rate'),(58,9,'_line_subtotal','38.97'),(59,9,'_line_subtotal_tax','1.36'),(60,9,'_line_total','38.97'),(61,9,'_line_tax','1.36'),(62,9,'_line_tax_data','a:2:{s:5:\"total\";a:1:{i:5;s:7:\"1.36395\";}s:8:\"subtotal\";a:1:{i:5;s:7:\"1.36395\";}}'),(63,10,'_product_id','12'),(64,10,'_variation_id','0'),(65,10,'_qty','2'),(66,10,'_tax_class',''),(67,10,'_line_subtotal','14.66'),(68,10,'_line_subtotal_tax','1.22'),(69,10,'_line_total','14.66'),(70,10,'_line_tax','1.22'),(71,10,'_line_tax_data','a:2:{s:5:\"total\";a:2:{i:3;s:7:\"1.06285\";i:4;s:8:\"0.157229\";}s:8:\"subtotal\";a:2:{i:3;s:7:\"1.06285\";i:4;s:8:\"0.157229\";}}'),(72,11,'method_id','flat_rate'),(73,11,'instance_id','3'),(74,11,'cost','15.00'),(75,11,'total_tax','1.09'),(76,11,'taxes','a:1:{s:5:\"total\";a:1:{i:3;s:6:\"1.0875\";}}'),(77,12,'rate_id','5'),(78,12,'label','CA reduced'),(79,12,'compound',''),(80,12,'tax_amount','1.36'),(81,12,'shipping_tax_amount','0'),(82,12,'rate_percent','3.5'),(83,13,'rate_id','3'),(84,13,'label','CA sales tax'),(85,13,'compound',''),(86,13,'tax_amount','1.06'),(87,13,'shipping_tax_amount','1.09'),(88,13,'rate_percent','7.25'),(89,14,'rate_id','4'),(90,14,'label','CA district'),(91,14,'compound','1'),(92,14,'tax_amount','0.16'),(93,14,'shipping_tax_amount','0'),(94,14,'rate_percent','1'),(95,15,'_product_id','15'),(96,15,'_variation_id','18'),(97,15,'_qty','2'),(98,15,'_tax_class',''),(99,15,'_line_subtotal','55'),(100,15,'_line_subtotal_tax','0'),(101,15,'_line_total','55'),(102,15,'_line_tax','0'),(103,15,'_line_tax_data','a:2:{s:5:\"total\";a:0:{}s:8:\"subtotal\";a:0:{}}'),(104,15,'pa_size','l'),(105,16,'method_id','flat_rate'),(106,16,'instance_id','5'),(107,16,'cost','25.00'),(108,16,'total_tax','0'),(109,16,'taxes','a:1:{s:5:\"total\";a:0:{}}'),(110,17,'_product_id','10'),(111,17,'_variation_id','0'),(112,17,'_qty','1'),(113,17,'_tax_class',''),(114,17,'_line_subtotal','19.95'),(115,17,'_line_subtotal_tax','1.66'),(116,17,'_line_total','17.45'),(117,17,'_line_tax','1.46'),(118,17,'_line_tax_data','a:2:{s:5:\"total\";a:2:{i:3;s:8:\"1.265125\";i:4;s:8:\"0.187151\";}s:8:\"subtotal\";a:2:{i:3;s:8:\"1.446375\";i:4;s:8:\"0.213964\";}}'),(119,18,'_product_id','14'),(120,18,'_variation_id','0'),(121,18,'_qty','1'),(122,18,'_tax_class',''),(123,18,'_line_subtotal','50'),(124,18,'_line_subtotal_tax','0'),(125,18,'_line_total','47.5'),(126,18,'_line_tax','0'),(127,18,'_line_tax_data','a:2:{s:5:\"total\";a:0:{}s:8:\"subtotal\";a:0:{}}'),(128,19,'method_id','flat_rate'),(129,19,'instance_id','3'),(130,19,'cost','15.00'),(131,19,'total_tax','1.09'),(132,19,'taxes','a:1:{s:5:\"total\";a:1:{i:3;s:6:\"1.0875\";}}'),(133,20,'rate_id','3'),(134,20,'label','CA sales tax'),(135,20,'compound',''),(136,20,'tax_amount','1.27'),(137,20,'shipping_tax_amount','1.09'),(138,20,'rate_percent','7.25'),(139,21,'rate_id','4'),(140,21,'label','CA district'),(141,21,'compound','1'),(142,21,'tax_amount','0.19'),(143,21,'shipping_tax_amount','0'),(144,21,'rate_percent','1'),(145,22,'discount_amount','5'),(146,22,'discount_amount_tax','0.21'),(147,22,'coupon_info','[20,\"cart5\",null,5]'),(148,23,'_product_id','15'),(149,23,'_variation_id','16'),(150,23,'_qty','4'),(151,23,'_tax_class',''),(152,23,'_line_subtotal','100'),(153,23,'_line_subtotal_tax','10'),(154,23,'_line_total','92'),(155,23,'_line_tax','9.2'),(156,23,'_line_tax_data','a:2:{s:5:\"total\";a:1:{i:1;s:3:\"9.2\";}s:8:\"subtotal\";a:1:{i:1;s:2:\"10\";}}'),(157,23,'pa_size','s'),(158,24,'method_id','flat_rate'),(159,24,'instance_id','1'),(160,24,'cost','10.00'),(161,24,'total_tax','1'),(162,24,'taxes','a:1:{s:5:\"total\";a:1:{i:1;s:1:\"1\";}}'),(163,25,'rate_id','1'),(164,25,'label','GST'),(165,25,'compound',''),(166,25,'tax_amount','9.2'),(167,25,'shipping_tax_amount','1'),(168,25,'rate_percent','10'),(169,26,'discount_amount','8'),(170,26,'discount_amount_tax','0.8'),(171,26,'coupon_info','[21,\"line2\",\"fixed_product\",2]'),(172,27,'_product_id','12'),(173,27,'_variation_id','0'),(174,27,'_qty','5'),(175,27,'_tax_class',''),(176,27,'_line_subtotal','36.65'),(177,27,'_line_subtotal_tax','3.67'),(178,27,'_line_total','36.65'),(179,27,'_line_tax','3.67'),(180,27,'_line_tax_data','a:2:{s:5:\"total\";a:1:{i:1;s:5:\"3.665\";}s:8:\"subtotal\";a:1:{i:1;s:5:\"3.665\";}}'),(181,28,'method_id','flat_rate'),(182,28,'instance_id','1'),(183,28,'cost','10.00'),(184,28,'total_tax','1'),(185,28,'taxes','a:1:{s:5:\"total\";a:1:{i:1;s:1:\"1\";}}'),(186,29,'rate_id','1'),(187,29,'label','GST'),(188,29,'compound',''),(189,29,'tax_amount','3.67'),(190,29,'shipping_tax_amount','1'),(191,29,'rate_percent','10'),(192,30,'_product_id','11'),(193,30,'_variation_id','0'),(194,30,'_qty','1'),(195,30,'_tax_class','reduced-rate'),(196,30,'_line_subtotal','12.99'),(197,30,'_line_subtotal_tax','0.65'),(198,30,'_line_total','12.99'),(199,30,'_line_tax','0.65'),(200,30,'_line_tax_data','a:2:{s:5:\"total\";a:1:{i:2;s:6:\"0.6495\";}s:8:\"subtotal\";a:1:{i:2;s:6:\"0.6495\";}}'),(201,31,'_product_id','13'),(202,31,'_variation_id','0'),(203,31,'_qty','1'),(204,31,'_tax_class',''),(205,31,'_line_subtotal','149'),(206,31,'_line_subtotal_tax','14.9'),(207,31,'_line_total','149'),(208,31,'_line_tax','14.9'),(209,31,'_line_tax_data','a:2:{s:5:\"total\";a:1:{i:1;s:4:\"14.9\";}s:8:\"subtotal\";a:1:{i:1;s:4:\"14.9\";}}'),(210,32,'method_id','free_shipping'),(211,32,'instance_id','2'),(212,32,'cost','0'),(213,32,'total_tax','0'),(214,32,'taxes','a:1:{s:5:\"total\";a:1:{i:1;s:1:\"0\";}}'),(215,33,'rate_id','2'),(216,33,'label','GST reduced'),(217,33,'compound',''),(218,33,'tax_amount','0.65'),(219,33,'shipping_tax_amount','0'),(220,33,'rate_percent','5'),(221,34,'rate_id','1'),(222,34,'label','GST'),(223,34,'compound',''),(224,34,'tax_amount','14.9'),(225,34,'shipping_tax_amount','0'),(226,34,'rate_percent','10'),(227,35,'_product_id','14'),(228,35,'_variation_id','0'),(229,35,'_qty','2'),(230,35,'_tax_class',''),(231,35,'_line_subtotal','100'),(232,35,'_line_subtotal_tax','0'),(233,35,'_line_total','100'),(234,35,'_line_tax','0'),(235,35,'_line_tax_data','a:2:{s:5:\"total\";a:0:{}s:8:\"subtotal\";a:0:{}}'),(236,36,'_product_id','15'),(237,36,'_variation_id','17'),(238,36,'_qty','2'),(239,36,'_tax_class',''),(240,36,'_line_subtotal','44'),(241,36,'_line_subtotal_tax','3.66'),(242,36,'_line_total','35.2'),(243,36,'_line_tax','2.93'),(244,36,'_line_tax_data','a:2:{s:5:\"total\";a:2:{i:3;s:5:\"2.552\";i:4;s:7:\"0.37752\";}s:8:\"subtotal\";a:2:{i:3;s:4:\"3.19\";i:4;s:6:\"0.4719\";}}'),(245,36,'pa_size','m'),(246,37,'method_id','flat_rate'),(247,37,'instance_id','3'),(248,37,'cost','15.00'),(249,37,'total_tax','1.09'),(250,37,'taxes','a:1:{s:5:\"total\";a:1:{i:3;s:6:\"1.0875\";}}'),(251,38,'rate_id','3'),(252,38,'label','CA sales tax'),(253,38,'compound',''),(254,38,'tax_amount','2.55'),(255,38,'shipping_tax_amount','1.09'),(256,38,'rate_percent','7.25'),(257,39,'rate_id','4'),(258,39,'label','CA district'),(259,39,'compound','1'),(260,39,'tax_amount','0.38'),(261,39,'shipping_tax_amount','0'),(262,39,'rate_percent','1'),(263,40,'discount_amount','8.8'),(264,40,'discount_amount_tax','0.73'),(265,40,'coupon_info','[24,\"solo20\",\"percent\",20]'),(266,41,'_product_id','10'),(267,41,'_variation_id','0'),(268,41,'_qty','1'),(269,41,'_tax_class',''),(270,41,'_line_subtotal','19.95'),(271,41,'_line_subtotal_tax','0'),(272,41,'_line_total','19.95'),(273,41,'_line_tax','0'),(274,41,'_line_tax_data','a:2:{s:5:\"total\";a:0:{}s:8:\"subtotal\";a:0:{}}'),(275,42,'method_id','flat_rate'),(276,42,'instance_id','5'),(277,42,'cost','25.00'),(278,42,'total_tax','0'),(279,42,'taxes','a:1:{s:5:\"total\";a:0:{}}'),(280,43,'_product_id','10'),(281,43,'_variation_id','0'),(282,43,'_qty','3'),(283,43,'_tax_class',''),(284,43,'_line_subtotal','59.85'),(285,43,'_line_subtotal_tax','5.99'),(286,43,'_line_total','51.37'),(287,43,'_line_tax','5.14'),(288,43,'_line_tax_data','a:2:{s:5:\"total\";a:1:{i:1;s:5:\"5.137\";}s:8:\"subtotal\";a:1:{i:1;s:5:\"5.985\";}}'),(289,44,'_product_id','11'),(290,44,'_variation_id','0'),(291,44,'_qty','2'),(292,44,'_tax_class','reduced-rate'),(293,44,'_line_subtotal','25.98'),(294,44,'_line_subtotal_tax','1.3'),(295,44,'_line_total','21.73'),(296,44,'_line_tax','1.09'),(297,44,'_line_tax_data','a:2:{s:5:\"total\";a:1:{i:2;s:6:\"1.0865\";}s:8:\"subtotal\";a:1:{i:2;s:5:\"1.299\";}}'),(298,45,'_product_id','15'),(299,45,'_variation_id','18'),(300,45,'_qty','1'),(301,45,'_tax_class',''),(302,45,'_line_subtotal','27.5'),(303,45,'_line_subtotal_tax','2.75'),(304,45,'_line_total','23.9'),(305,45,'_line_tax','2.39'),(306,45,'_line_tax_data','a:2:{s:5:\"total\";a:1:{i:1;s:4:\"2.39\";}s:8:\"subtotal\";a:1:{i:1;s:4:\"2.75\";}}'),(307,45,'pa_size','l'),(308,46,'method_id','flat_rate'),(309,46,'instance_id','1'),(310,46,'cost','10.00'),(311,46,'total_tax','1'),(312,46,'taxes','a:1:{s:5:\"total\";a:1:{i:1;s:1:\"1\";}}'),(313,47,'rate_id','1'),(314,47,'label','GST'),(315,47,'compound',''),(316,47,'tax_amount','7.53'),(317,47,'shipping_tax_amount','1'),(318,47,'rate_percent','10'),(319,48,'rate_id','2'),(320,48,'label','GST reduced'),(321,48,'compound',''),(322,48,'tax_amount','1.09'),(323,48,'shipping_tax_amount','0'),(324,48,'rate_percent','5'),(325,49,'discount_amount','11.33'),(326,49,'discount_amount_tax','1.01'),(327,49,'coupon_info','[19,\"pct10\",\"percent\",10]'),(328,50,'discount_amount','5'),(329,50,'discount_amount_tax','0.41'),(330,50,'coupon_info','[20,\"cart5\",null,5]');
/*!40000 ALTER TABLE `wp_woocommerce_order_itemmeta` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_woocommerce_order_items`
--

DROP TABLE IF EXISTS `wp_woocommerce_order_items`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_woocommerce_order_items` (
  `order_item_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `order_item_name` text CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `order_item_type` varchar(200) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `order_id` bigint unsigned NOT NULL,
  PRIMARY KEY (`order_item_id`),
  KEY `order_id` (`order_id`)
) ENGINE=InnoDB AUTO_INCREMENT=51 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_woocommerce_order_items`
--

LOCK TABLES `wp_woocommerce_order_items` WRITE;
/*!40000 ALTER TABLE `wp_woocommerce_order_items` DISABLE KEYS */;
INSERT INTO `wp_woocommerce_order_items` VALUES (1,'Harbour mug','line_item',25),(2,'Harbour tee - M','line_item',25),(3,'Flat rate','shipping',25),(4,'AU-GST-1','tax',25),(5,'Desk lamp','line_item',26),(6,'Free shipping','shipping',26),(7,'AU-GST-1','tax',26),(8,'pct10','coupon',26),(9,'Field guide','line_item',27),(10,'Poster','line_item',27),(11,'Flat rate','shipping',27),(12,'US-CA-CA REDUCED-1','tax',27),(13,'US-CA-CA SALES TAX-1','tax',27),(14,'US-CA-CA DISTRICT-2','tax',27),(15,'Harbour tee - L','line_item',28),(16,'International','shipping',28),(17,'Harbour mug','line_item',29),(18,'Gift card','line_item',29),(19,'Flat rate','shipping',29),(20,'US-CA-CA SALES TAX-1','tax',29),(21,'US-CA-CA DISTRICT-2','tax',29),(22,'cart5','coupon',29),(23,'Harbour tee - S','line_item',30),(24,'Flat rate','shipping',30),(25,'AU-GST-1','tax',30),(26,'line2','coupon',30),(27,'Poster','line_item',32),(28,'Flat rate','shipping',32),(29,'AU-GST-1','tax',32),(30,'Field guide','line_item',33),(31,'Desk lamp','line_item',33),(32,'Free shipping','shipping',33),(33,'AU-GST REDUCED-1','tax',33),(34,'AU-GST-1','tax',33),(35,'Gift card','line_item',35),(36,'Harbour tee - M','line_item',36),(37,'Flat rate','shipping',36),(38,'US-CA-CA SALES TAX-1','tax',36),(39,'US-CA-CA DISTRICT-2','tax',36),(40,'solo20','coupon',36),(41,'Harbour mug','line_item',37),(42,'International','shipping',37),(43,'Harbour mug','line_item',38),(44,'Field guide','line_item',38),(45,'Harbour tee - L','line_item',38),(46,'Flat rate','shipping',38),(47,'AU-GST-1','tax',38),(48,'AU-GST REDUCED-1','tax',38),(49,'pct10','coupon',38),(50,'cart5','coupon',38);
/*!40000 ALTER TABLE `wp_woocommerce_order_items` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_woocommerce_payment_tokenmeta`
--

DROP TABLE IF EXISTS `wp_woocommerce_payment_tokenmeta`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_woocommerce_payment_tokenmeta` (
  `meta_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `payment_token_id` bigint unsigned NOT NULL,
  `meta_key` varchar(255) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci DEFAULT NULL,
  `meta_value` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci,
  PRIMARY KEY (`meta_id`),
  KEY `payment_token_id` (`payment_token_id`),
  KEY `meta_key` (`meta_key`(32))
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_woocommerce_payment_tokenmeta`
--

LOCK TABLES `wp_woocommerce_payment_tokenmeta` WRITE;
/*!40000 ALTER TABLE `wp_woocommerce_payment_tokenmeta` DISABLE KEYS */;
/*!40000 ALTER TABLE `wp_woocommerce_payment_tokenmeta` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_woocommerce_payment_tokens`
--

DROP TABLE IF EXISTS `wp_woocommerce_payment_tokens`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_woocommerce_payment_tokens` (
  `token_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `gateway_id` varchar(200) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `token` text CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `user_id` bigint unsigned NOT NULL DEFAULT '0',
  `type` varchar(200) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `is_default` tinyint(1) NOT NULL DEFAULT '0',
  PRIMARY KEY (`token_id`),
  KEY `user_id` (`user_id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_woocommerce_payment_tokens`
--

LOCK TABLES `wp_woocommerce_payment_tokens` WRITE;
/*!40000 ALTER TABLE `wp_woocommerce_payment_tokens` DISABLE KEYS */;
/*!40000 ALTER TABLE `wp_woocommerce_payment_tokens` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_woocommerce_shipping_zone_locations`
--

DROP TABLE IF EXISTS `wp_woocommerce_shipping_zone_locations`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_woocommerce_shipping_zone_locations` (
  `location_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `zone_id` bigint unsigned NOT NULL,
  `location_code` varchar(200) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `location_type` varchar(40) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  PRIMARY KEY (`location_id`),
  KEY `zone_id` (`zone_id`),
  KEY `location_type_code` (`location_type`(10),`location_code`(20))
) ENGINE=InnoDB AUTO_INCREMENT=3 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_woocommerce_shipping_zone_locations`
--

LOCK TABLES `wp_woocommerce_shipping_zone_locations` WRITE;
/*!40000 ALTER TABLE `wp_woocommerce_shipping_zone_locations` DISABLE KEYS */;
INSERT INTO `wp_woocommerce_shipping_zone_locations` VALUES (1,1,'AU','country'),(2,2,'US','country');
/*!40000 ALTER TABLE `wp_woocommerce_shipping_zone_locations` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_woocommerce_shipping_zone_methods`
--

DROP TABLE IF EXISTS `wp_woocommerce_shipping_zone_methods`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_woocommerce_shipping_zone_methods` (
  `zone_id` bigint unsigned NOT NULL,
  `instance_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `method_id` varchar(200) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `method_order` bigint unsigned NOT NULL,
  `is_enabled` tinyint(1) NOT NULL DEFAULT '1',
  PRIMARY KEY (`instance_id`),
  KEY `zone_id` (`zone_id`),
  KEY `method_id` (`method_id`(20))
) ENGINE=InnoDB AUTO_INCREMENT=6 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_woocommerce_shipping_zone_methods`
--

LOCK TABLES `wp_woocommerce_shipping_zone_methods` WRITE;
/*!40000 ALTER TABLE `wp_woocommerce_shipping_zone_methods` DISABLE KEYS */;
INSERT INTO `wp_woocommerce_shipping_zone_methods` VALUES (1,1,'flat_rate',1,1),(1,2,'free_shipping',2,1),(2,3,'flat_rate',1,1),(2,4,'free_shipping',2,1),(0,5,'flat_rate',1,1);
/*!40000 ALTER TABLE `wp_woocommerce_shipping_zone_methods` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_woocommerce_shipping_zones`
--

DROP TABLE IF EXISTS `wp_woocommerce_shipping_zones`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_woocommerce_shipping_zones` (
  `zone_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `zone_name` varchar(200) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `zone_order` bigint unsigned NOT NULL,
  PRIMARY KEY (`zone_id`),
  KEY `zone_order_id` (`zone_order`,`zone_id`)
) ENGINE=InnoDB AUTO_INCREMENT=3 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_woocommerce_shipping_zones`
--

LOCK TABLES `wp_woocommerce_shipping_zones` WRITE;
/*!40000 ALTER TABLE `wp_woocommerce_shipping_zones` DISABLE KEYS */;
INSERT INTO `wp_woocommerce_shipping_zones` VALUES (1,'Australia',1),(2,'United States',2);
/*!40000 ALTER TABLE `wp_woocommerce_shipping_zones` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_woocommerce_tax_rate_locations`
--

DROP TABLE IF EXISTS `wp_woocommerce_tax_rate_locations`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_woocommerce_tax_rate_locations` (
  `location_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `location_code` varchar(200) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  `tax_rate_id` bigint unsigned NOT NULL,
  `location_type` varchar(40) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL,
  PRIMARY KEY (`location_id`),
  KEY `tax_rate_id` (`tax_rate_id`),
  KEY `location_type_code` (`location_type`(10),`location_code`(20))
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_woocommerce_tax_rate_locations`
--

LOCK TABLES `wp_woocommerce_tax_rate_locations` WRITE;
/*!40000 ALTER TABLE `wp_woocommerce_tax_rate_locations` DISABLE KEYS */;
/*!40000 ALTER TABLE `wp_woocommerce_tax_rate_locations` ENABLE KEYS */;
UNLOCK TABLES;

--
-- Table structure for table `wp_woocommerce_tax_rates`
--

DROP TABLE IF EXISTS `wp_woocommerce_tax_rates`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `wp_woocommerce_tax_rates` (
  `tax_rate_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `tax_rate_country` varchar(2) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `tax_rate_state` varchar(200) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `tax_rate` varchar(8) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `tax_rate_name` varchar(200) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  `tax_rate_priority` bigint unsigned NOT NULL,
  `tax_rate_compound` int NOT NULL DEFAULT '0',
  `tax_rate_shipping` int NOT NULL DEFAULT '1',
  `tax_rate_order` bigint unsigned NOT NULL,
  `tax_rate_class` varchar(200) CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci NOT NULL DEFAULT '',
  PRIMARY KEY (`tax_rate_id`),
  KEY `tax_rate_country` (`tax_rate_country`),
  KEY `tax_rate_state` (`tax_rate_state`(2)),
  KEY `tax_rate_class` (`tax_rate_class`(10)),
  KEY `tax_rate_priority` (`tax_rate_priority`)
) ENGINE=InnoDB AUTO_INCREMENT=6 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci;
/*!40101 SET character_set_client = @saved_cs_client */;

--
-- Dumping data for table `wp_woocommerce_tax_rates`
--

LOCK TABLES `wp_woocommerce_tax_rates` WRITE;
/*!40000 ALTER TABLE `wp_woocommerce_tax_rates` DISABLE KEYS */;
INSERT INTO `wp_woocommerce_tax_rates` VALUES (1,'AU','','10.0000','GST',1,0,1,0,''),(2,'AU','','5.0000','GST reduced',1,0,1,0,'reduced-rate'),(3,'US','CA','7.2500','CA sales tax',1,0,1,0,''),(4,'US','CA','1.0000','CA district',2,1,0,0,''),(5,'US','CA','3.5000','CA reduced',1,0,0,0,'reduced-rate');
/*!40000 ALTER TABLE `wp_woocommerce_tax_rates` ENABLE KEYS */;
UNLOCK TABLES;
/*!40103 SET TIME_ZONE=@OLD_TIME_ZONE */;

/*!40101 SET SQL_MODE=@OLD_SQL_MODE */;
/*!40014 SET FOREIGN_KEY_CHECKS=@OLD_FOREIGN_KEY_CHECKS */;
/*!40014 SET UNIQUE_CHECKS=@OLD_UNIQUE_CHECKS */;
/*!40101 SET CHARACTER_SET_CLIENT=@OLD_CHARACTER_SET_CLIENT */;
/*!40101 SET CHARACTER_SET_RESULTS=@OLD_CHARACTER_SET_RESULTS */;
/*!40101 SET COLLATION_CONNECTION=@OLD_COLLATION_CONNECTION */;
/*!40111 SET SQL_NOTES=@OLD_SQL_NOTES */;

-- Dump completed
